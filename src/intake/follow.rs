//! Scratch-only automatic replay. There is no user-supplied path or Codex home
//! discovery. Only this test database's private synthetic folder is eligible.
use super::{Action, MAX_EVENT, MAX_SNAPSHOT, Session, transcript};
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

fn list(path: &Path) -> Result<HashMap<String, Stamp>> {
    let mut found = HashMap::new();
    private_tree(path)?;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".jsonl")) else {
            continue;
        };
        if id.starts_with("fiction-")
            && valid_id(id).is_ok()
            && let Ok(meta) = entry.path().symlink_metadata()
            && meta.is_file()
            && meta.nlink() == 1
        {
            found.insert(id.to_owned(), stamp(&meta));
        }
    }
    Ok(found)
}

fn read(path: &Path, expected: Stamp) -> Result<Vec<u8>> {
    private_tree(path.parent().context("Missing rehearsal directory")?)?;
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

async fn ingest(db: &Store, id: &str, bytes: &[u8], at: DateTime<Utc>) -> Result<()> {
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

async fn scan(db: &Store, root: PathBuf, at: DateTime<Utc>) -> Result<()> {
    let mut previous = HashMap::new();
    let mut warned = false;
    loop {
        let path = root.clone();
        let files = spawn_blocking(move || list(&path)).await??;
        let mut accepted = HashMap::new();
        let mut failed = false;
        for (id, info) in files {
            if previous.get(&id) != Some(&info) {
                let path = root.join(format!("{id}.jsonl"));
                let result = match spawn_blocking(move || read(&path, info)).await? {
                    Ok(bytes) => ingest(db, &id, &bytes, at).await,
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

pub async fn follow_fixtures(db: &Store, at: DateTime<Utc>) -> Result<()> {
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
