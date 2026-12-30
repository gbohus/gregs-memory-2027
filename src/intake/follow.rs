//! Scratch-only automatic replay. There is no user-supplied path or Codex home
//! discovery. Only this test database's private synthetic folder is eligible.
use super::{Action, ExecFixture, MAX_EVENT, Session, exec_fixture, transcript};
use crate::store::{Store, valid_id};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File, Metadata},
    io::{BufRead, BufReader, Read, Seek},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{io::AsyncSeekExt, task::spawn_blocking};

fn folder(socket: &str, database: &str) -> Result<PathBuf> {
    valid_id(database)?;
    ensure!(
        database.starts_with("gm27_test_"),
        "Fixture replay requires a disposable test database"
    );
    let socket = Path::new(socket);
    let base = socket.parent().context("Missing lab directory")?;
    ensure!(
        socket.is_absolute() && socket.ends_with("run") && base.ends_with(".local"),
        "Expected the private lab socket"
    );
    let root = base.join("rehearsals").join(database);
    private_tree(&root)?;
    Ok(root)
}

fn private_tree(root: &Path) -> Result<()> {
    for path in root.ancestors().take(3) {
        let meta = path.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.mode() & 0o077 == 0,
            "Expected a private rehearsal directory"
        );
    }
    Ok(())
}

// Metadata avoids reading unchanged snapshots on every poll. Reconciliation
// still checks the entire accepted prefix whenever the file changes.
type Stamp = (u64, u64, u64, i64, i64);
fn stamp(meta: &Metadata) -> Stamp {
    (
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
    )
}

// Only the new test profile inside this scratch directory is eligible.
// Never consult CODEX_HOME, a transcript path from a hook or the user's home.
fn exec_rollouts(root: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut dir = root.to_owned();
    for name in ["codex", "sessions"] {
        dir.push(name);
        if !dir
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.mode() & 0o077 == 0)
        {
            return Ok(vec![]);
        }
    }
    let mut dirs = vec![dir];
    for digits in [4, 2, 2] {
        let mut next = Vec::new();
        for dir in dirs {
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let name = entry.file_name();
                if name.as_encoded_bytes().len() == digits
                    && name.as_encoded_bytes().iter().all(u8::is_ascii_digit)
                    && let Ok(m) = entry.path().symlink_metadata()
                    && m.is_dir()
                    && m.mode() & 0o077 == 0
                {
                    next.push(entry.path());
                }
            }
        }
        dirs = next;
    }
    let mut logs = Vec::new();
    for dir in dirs {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if let Some(stem) = name.to_str().and_then(|s| s.strip_suffix(".jsonl"))
                && let Some(rest) = stem.strip_prefix("rollout-")
                && let Some((date, id)) = rest.split_at_checked(19)
                && chrono::NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H-%M-%S").is_ok()
                && let Some(id) = id.strip_prefix('-')
                && id.len() == 36
                && uuid::Uuid::try_parse(id).is_ok()
            {
                logs.push((format!("fiction-exec-{id}"), entry.path()));
            }
        }
    }
    Ok(logs)
}

fn list(path: &Path) -> Result<HashMap<String, (PathBuf, Stamp)>> {
    private_tree(path)?;
    let mut candidates = exec_rollouts(path)?;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".jsonl"))
            && id.starts_with("fiction-")
            && !id.starts_with("fiction-exec-")
            && valid_id(id).is_ok()
        {
            candidates.push((id.to_owned(), entry.path()));
        }
    }
    let mut found = HashMap::new();
    for (id, candidate) in candidates {
        if let Ok(meta) = candidate.symlink_metadata()
            && meta.is_file()
            && meta.nlink() == 1
        {
            ensure!(
                found.insert(id, (candidate, stamp(&meta))).is_none(),
                "Ambiguous rehearsal file"
            );
        }
    }
    Ok(found)
}

pub(super) struct Fixture {
    pub(super) reader: tokio::io::BufReader<tokio::fs::File>,
    path: PathBuf,
    expected: Stamp,
}

fn check_version(meta: &Metadata, prior: Stamp) -> Result<Stamp> {
    let next = stamp(meta);
    ensure!(
        meta.is_file()
            && meta.nlink() == 1
            && (next == prior || (next.0 == prior.0 && next.1 == prior.1 && next.2 > prior.2)),
        "Fixture changed while reading"
    );
    Ok(next)
}

impl Fixture {
    pub(super) fn len(&self) -> u64 {
        self.expected.2
    }

    async fn version(&self, prior: Stamp) -> Result<Stamp> {
        let file = check_version(&self.reader.get_ref().metadata().await?, prior)?;
        check_version(&tokio::fs::symlink_metadata(&self.path).await?, file)
    }

    pub(super) async fn verify_append(&mut self, observed: Sha256) -> Result<bool> {
        let latest = self.version(self.expected).await?;
        if latest == self.expected {
            return Ok(false);
        }
        // Size alone cannot distinguish a pure append from an edit plus an
        // append. Re-read exactly the observed bytes on the same descriptor.
        let len = usize::try_from(self.len())?;
        self.reader.rewind().await?;
        let checked = super::hash_prefix(&mut self.reader, len).await?;
        ensure!(
            checked.finalize() == observed.finalize(),
            "Fixture prefix changed during scan"
        );
        self.version(latest).await?;
        Ok(true)
    }
}

fn open(root: &Path, path: PathBuf, expected: Stamp) -> Result<(Fixture, Vec<u8>)> {
    private_tree(root)?;
    for parent in path.ancestors().skip(1).take_while(|p| *p != root) {
        let meta = parent.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.mode() & 0o077 == 0,
            "Expected private fixture directories"
        );
    }
    let mut file = File::open(&path)?;
    check_version(&file.metadata()?, expected)?;
    // Scope comes from the header. Reconciliation reads the same descriptor
    // from byte zero and verifies its checkpoint under the session lock.
    let mut header = Vec::new();
    BufReader::new((&file).take(MAX_EVENT as u64 + 1)).read_until(b'\n', &mut header)?;
    ensure!(
        header.ends_with(b"\n") && header.len() <= MAX_EVENT,
        "Incomplete fixture header"
    );
    file.rewind()?;
    let reader = tokio::io::BufReader::with_capacity(MAX_EVENT, tokio::fs::File::from_std(file));
    Ok((
        Fixture {
            reader,
            path,
            expected,
        },
        header,
    ))
}

async fn ingest(
    db: &Store,
    root: &Path,
    id: &str,
    file: Fixture,
    header: &[u8],
    at: DateTime<Utc>,
) -> Result<()> {
    // Validate the envelope before deriving a reading scope. Never trust
    // cwd as an input path or a user-supplied project name.
    if let Some(uuid) = id.strip_prefix("fiction-exec-") {
        let (cwd, fork) = exec_fixture::header(header, uuid)?;
        // These are fixed locations inside one disposable profile. Compare
        // exact names only. Never follow a directory supplied by a transcript.
        let project = [
            ("work", Some("Atlas")),
            ("lantern", Some("Lantern")),
            ("personal", None),
        ]
        .into_iter()
        .find(|(dir, _)| root.join(dir).to_str() == Some(cwd.as_str()))
        .context("Unknown fixture workspace")?
        .1;
        let scope = match project {
            Some(name) => format!("sim-{}", name.to_ascii_lowercase()),
            None => format!("sim-{id}"),
        };
        let session = Session {
            id,
            project: &scope,
            projectless: project.is_none(),
        };
        session
            .apply_source(
                db,
                Action::Follow(header, at),
                Some(ExecFixture {
                    id: uuid,
                    cwd: &cwd,
                    project,
                    fork,
                }),
                Some(file),
            )
            .await?;
        return Ok(());
    }
    let projectless = transcript::parse(header, id, "/demo/Atlas", true, &mut None).is_err();
    if projectless {
        transcript::parse(header, id, "/demo/Personal", true, &mut None)?;
    }
    let personal = format!("sim-{id}");
    let session = Session {
        id,
        projectless,
        project: if projectless { &personal } else { "sim-atlas" },
    };
    session
        .apply_source(db, Action::Follow(header, at), None, Some(file))
        .await?;
    Ok(())
}

// Even a malformed header can identify a previously bound conversation by
// filename. An older follower must never reopen a gap after another follower
// has already accepted the repaired or longer file.
async fn hold_failed_version(
    db: &Store,
    id: &str,
    path: &Path,
    observed: Stamp,
    at: DateTime<Utc>,
) -> Result<()> {
    let mut client = db.client().await?;
    let tx = client.transaction().await?;
    let bound = tx
        .query_opt(
            "SELECT 1 FROM gm.intake_sessions WHERE session_id=$1
         AND hook_mode IN ('hook','signal') AND NOT partial FOR UPDATE",
            &[&id],
        )
        .await?;
    if bound.is_some()
        && !tokio::fs::symlink_metadata(path)
            .await
            .is_ok_and(|meta| stamp(&meta) != observed)
    {
        tx.execute(
            "UPDATE gm.intake_sessions SET partial=true, partial_since=$2 WHERE session_id=$1",
            &[&id, &at.date_naive()],
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn scan(db: &Store, root: PathBuf, fixed: Option<DateTime<Utc>>) -> Result<()> {
    let mut previous = HashMap::new();
    let mut warned = false;
    loop {
        let path = root.clone();
        let files = spawn_blocking(move || list(&path)).await??;
        let mut accepted = HashMap::new();
        let mut failed = false;
        for (id, (path, info)) in files {
            if previous.get(&id) != Some(&info) {
                let base = root.clone();
                let candidate = path.clone();
                let read_result = spawn_blocking(move || open(&base, candidate, info)).await?;
                // Observe this file version on each scan, including after a restart.
                let at = fixed.unwrap_or_else(Utc::now);
                let result = match read_result {
                    Ok((file, header)) => ingest(db, &root, &id, file, &header, at).await,
                    Err(error) => Err(error),
                };
                if result.is_err() {
                    // A broken conversation cannot block unrelated files. Retry
                    // transient failures and never print the rejected data.
                    failed = true;
                    let _ = hold_failed_version(db, &id, &path, info, at).await;
                    continue;
                }
            }
            accepted.insert(id, info);
        }
        if failed && !warned {
            eprintln!("A fictional transcript is incomplete or unavailable. Retrying.");
        }
        warned = failed;
        previous = accepted;
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
}

pub async fn follow_fixtures(db: &Store, at: Option<DateTime<Utc>>) -> Result<()> {
    let settings = db
        .client()
        .await?
        .query_one(
            "SELECT current_setting('unix_socket_directories'),current_database()::text",
            &[],
        )
        .await?;
    let root = folder(settings.try_get(0)?, settings.try_get(1)?)?;
    tokio::select! {
        result = scan(db,root,at) => result,
        _ = db.worker() => Ok(()),
        stopped = tokio::signal::ctrl_c() => Ok(stopped?),
    }
}
