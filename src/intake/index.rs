//! Read only the active filename from the disposable Codex profile. A revert
//! leaves old files intact, so modification times cannot select the current one.
use anyhow::{Context, Result, ensure};
use std::{
    io::ErrorKind,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use uuid::Uuid;

type FileStamp = (u64, u64, u64, i64, i64, i64, i64);

#[derive(Clone, PartialEq, Eq, Debug, serde::Serialize)]
pub(super) struct IndexStamp {
    database: FileStamp,
    wal: Option<FileStamp>,
}

pub(super) fn stamp(root: &Path) -> Result<IndexStamp> {
    let home = root.join("codex");
    let parent = root.symlink_metadata()?;
    ensure!(
        root.is_absolute() && parent.is_dir() && parent.mode() & 0o077 == 0,
        "Expected a private fixture directory"
    );
    let owner = parent.uid();
    let dir = home.symlink_metadata()?;
    ensure!(
        dir.is_dir() && dir.uid() == owner && dir.mode() & 0o077 == 0,
        "Expected a private fixture profile"
    );
    let inspect = |name: &str| -> Result<Option<FileStamp>> {
        let m = match home.join(name).symlink_metadata() {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        ensure!(
            m.is_file() && m.nlink() == 1 && m.uid() == owner && m.mode() & 0o077 == 0,
            "Unsafe fixture index or sidecar"
        );
        Ok(Some((
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )))
    };
    // SQLite readers update shared memory even in read-only mode. Check
    // its safety without invalidating the cache on every successful read.
    inspect("state_5.sqlite-shm")?;
    inspect("state_5.sqlite-journal")?;
    Ok(IndexStamp {
        database: inspect("state_5.sqlite")?.context("Missing fixture index")?,
        wal: inspect("state_5.sqlite-wal")?,
    })
}

/// Return an untrusted name for exact comparison with independently verified
/// candidates. Never open, canonicalize or stat the path supplied by SQLite.
pub(super) fn active(root: &Path, session: Uuid) -> Result<PathBuf> {
    let before = stamp(root)?;
    // Only a typed UUID is interpolated. Bound each result before SQLite
    // emits JSON, and reject duplicate rows instead of choosing one.
    let sql = format!(
        "PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;
         SELECT CASE WHEN typeof(rollout_path)='text'
           AND length(CAST(rollout_path AS BLOB)) BETWEEN 1 AND 1024
           AND instr(rollout_path,char(0))=0 THEN rollout_path END AS path
         FROM main.threads WHERE id='{session}' LIMIT 2;"
    );
    let result = Command::new("/usr/bin/sqlite3")
        .env_clear()
        .args([
            "-readonly",
            "-nofollow",
            "-safe",
            "-batch",
            "-bail",
            "-init",
            "/dev/null",
            "-json",
        ])
        .arg(root.join("codex/state_5.sqlite"))
        .arg(sql)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    ensure!(
        result.status.success() && result.stdout.len() <= 16 * 1024 && stamp(root)? == before,
        "Unavailable or changing fixture index"
    );
    #[derive(serde::Deserialize)]
    struct Row {
        path: String,
    }
    let [row]: [Row; 1] = serde_json::from_slice(&result.stdout)
        .map_err(|_| anyhow::anyhow!("Expected one active fixture transcript"))?;
    ensure!(
        Path::new(&row.path).is_absolute() && !row.path.chars().any(char::is_control),
        "Invalid fixture transcript name"
    );
    Ok(PathBuf::from(row.path))
}
