//! Scratch-only automatic replay. There is no user-supplied path or Codex home
//! discovery. Only this test database's private synthetic folder is eligible.
use super::{Action, ExecFixture, MAX_EVENT, MAX_SNAPSHOT, Session, exec_fixture, transcript};
use crate::store::{Store, valid_id};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use std::{
    collections::HashMap,
    fs::{self, File, Metadata},
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::task::spawn_blocking;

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

fn read(root: &Path, path: &Path, expected: Stamp) -> Result<Vec<u8>> {
    private_tree(root)?;
    for parent in path.ancestors().skip(1).take_while(|p| *p != root) {
        let meta = parent.symlink_metadata()?;
        ensure!(
            meta.is_dir() && meta.mode() & 0o077 == 0,
            "Expected private fixture directories"
        );
    }
    let file = File::open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.nlink() == 1 && stamp(&meta) == expected,
        "Fixture changed before reading"
    );
    let mut bytes = Vec::new();
    (&file)
        .take(MAX_SNAPSHOT as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        stamp(&file.metadata()?) == expected,
        "Fixture changed while reading"
    );
    Ok(bytes)
}

async fn ingest(db: &Store, root: &Path, id: &str, bytes: &[u8], at: DateTime<Utc>) -> Result<()> {
    let header = bytes
        .split_inclusive(|b| *b == b'\n')
        .next()
        .context("Empty fixture")?;
    ensure!(
        header.ends_with(b"\n") && header.len() <= MAX_EVENT,
        "Incomplete fixture header"
    );
    // Validate the envelope before deriving a reading scope. Never trust
    // cwd as an input path or a user-supplied project name.
    if let Some(uuid) = id.strip_prefix("fiction-exec-") {
        let work = root.join("work");
        let cwd = work.to_str().context("Invalid rehearsal path")?;
        exec_fixture::parse(header, uuid, cwd, true, &mut None)?;
        let session = Session {
            id,
            project: "sim-atlas",
            projectless: false,
        };
        session
            .apply_source(
                db,
                Action::Follow(bytes, at),
                Some(ExecFixture { id: uuid, cwd }),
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
    session.apply(db, Action::Follow(bytes, at)).await?;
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
                let read_result = spawn_blocking(move || read(&base, &path, info)).await?;
                // The receipt time follows the read, including after a restart.
                let at = fixed.unwrap_or_else(Utc::now);
                let result = match read_result {
                    Ok(bytes) => ingest(db, &root, &id, &bytes, at).await,
                    Err(error) => Err(error),
                };
                if result.is_err() {
                    // A broken conversation cannot block unrelated files. Retry
                    // transient failures and never print the rejected data.
                    failed = true;
                    // Even when the header no longer parses, the filename
                    // identifies a previously bound session in this database.
                    // Only hold that existing session, never rebind a source.
                    if let Ok(client) = db.client().await {
                        let _ = client
                            .execute(
                                "UPDATE gm.intake_sessions SET partial=true, partial_since=$2
                             WHERE session_id=$1 AND hook_mode IN ('hook','signal') AND NOT partial",
                                &[&id, &at.date_naive()],
                            )
                            .await;
                    }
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
