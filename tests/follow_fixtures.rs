//! Real follower process, disposable fixture directory and PostgreSQL database.
//! Only the follower reads the files and runs the worker.
use anyhow::{Context, Result, ensure};
use greg_memory::{
    intake::{Action, MAX_SNAPSHOT, Session},
    model::{Lens, Snapshot, Status},
    store::{Store, valid_id},
};
use serde_json::json;
use std::{
    env, fs,
    io::{Seek, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::time::{sleep, timeout};
use tokio_postgres::{Config, NoTls};
use uuid::Uuid;

const AT: &str = "2027-01-07T12:00:00Z";
const ATLAS: &str = "sim-atlas";
const CHANGE: &str = "We changed the database to JuniperDB.";

struct Follower(Child);

impl Drop for Follower {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Follower {
    fn start() -> Result<Self> {
        Ok(Self(
            Command::new(env!("CARGO_BIN_EXE_gm"))
                .args(["follow-fixtures", "--at", AT])
                .stdin(Stdio::null())
                .spawn()?,
        ))
    }

    async fn wait(
        &mut self,
        db: &Store,
        project: &str,
        count: usize,
        gap: bool,
    ) -> Result<Snapshot> {
        timeout(Duration::from_secs(12), async {
            loop {
                ensure!(self.0.try_wait()?.is_none(), "Follower exited early");
                let view = db.recall(project, Lens::default()).await?;
                ensure!(
                    view.failed == 0 && view.evidence.len() <= count,
                    "Failed or duplicate source"
                );
                if view.pending == 0
                    && view.evidence.len() == count
                    && view.awaiting_transcript == gap
                {
                    return Ok(view);
                }
                sleep(Duration::from_millis(40)).await;
            }
        })
        .await
        .with_context(|| format!("Waiting for {count} sources in {project}, gap={gap}"))?
    }
}

struct Fixture {
    id: String,
    path: PathBuf,
    file: fs::File,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let (Ok(ours), Ok(current)) = (self.file.metadata(), self.path.symlink_metadata())
            && (ours.dev(), ours.ino()) == (current.dev(), current.ino())
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

impl Fixture {
    fn new(dir: &Path, cwd: &str, text: &str) -> Result<Self> {
        let id = format!("fiction-{}", Uuid::new_v4().simple());
        let path = dir.join(format!("{id}.jsonl"));
        let file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)?;
        let mut fixture = Self { id, path, file };
        let header = json!({"type":"session_meta", "timestamp":"2027-01-02T08:59:00Z",
            "payload":{"id":fixture.id,"thread_source":"user","originator":"Codex Desktop",
                       "history_mode":"paginated","cwd":cwd}});
        writeln!(fixture.file, "{header}")?;
        fixture.file.write_all(prompt(1, text).as_bytes())?;
        Ok(fixture)
    }
}

// Deliberately reuse message and turn IDs across conversations.
fn prompt(n: u8, text: &str) -> String {
    let record = json!({"type":"response_item","timestamp":format!("2027-01-0{}T10:00:00Z",n+2),
        "payload":{"type":"message","id":format!("msg-{n}"),"role":"user",
            "content":[{"type":"input_text","text":text}],
            "internal_chat_message_metadata_passthrough":{
                "turn_id":format!("turn-{n}"),"content_item_kinds":["text"]}}});
    format!("{record}\n")
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn a_fresh_follower_recovers_a_partial_change_once_and_keeps_personal_text_separate()
-> Result<()> {
    let database = env::var("GM_DATABASE")?;
    valid_id(&database)?;
    ensure!(database.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    let socket = PathBuf::from(env::var_os("GM_SOCKET").context("Missing lab socket")?);
    let home = socket
        .parent()
        .context("Missing lab directory")?
        .join("rehearsals");
    let dir = home.join(&database);
    for path in [&home, &dir] {
        if !path.try_exists()? {
            fs::DirBuilder::new().mode(0o700).create(path)?;
        }
        let info = path.symlink_metadata()?;
        ensure!(
            info.is_dir() && info.mode() & 0o077 == 0,
            "Expected a private directory"
        );
    }
    ensure!(
        dir.read_dir()?.next().is_none(),
        "A rehearsal is already active"
    );

    let mut first = Fixture::new(&dir, "/demo/Atlas", "I chose FernDB as the database.")?;
    let mut follower = Follower::start()?;
    let initial = follower.wait(&db, ATLAS, 1, false).await?;
    assert_eq!(initial.evidence[0].origin.conversation_id, first.id);
    assert_eq!(initial.evidence[0].origin.message_id, "msg-1");
    let second = Fixture::new(&dir, "/demo/Atlas", "We chose Rust for this project.")?;
    let mut personal = Fixture::new(&dir, "/demo/Personal", "I chose SlateDB as the database.")?;
    let private_scope = format!("sim-{}", personal.id);
    let private = follower.wait(&db, &private_scope, 1, false).await?;
    let origin = &private.evidence[0].origin;
    assert_eq!(origin.conversation_id, personal.id);
    assert!(origin.project_id.is_none() && origin.project.is_none());
    assert_eq!(private.answers[0].value.as_deref(), Some("SlateDB"));
    let atlas = follower.wait(&db, ATLAS, 2, false).await?;
    assert!(
        atlas
            .evidence
            .iter()
            .any(|e| e.origin.conversation_id == second.id)
    );
    assert!(!serde_json::to_string(&atlas)?.contains("SlateDB"));

    // Cross the stdin snapshot limit with individually small, ignored records.
    // A restart must still recover the split decision exactly once.
    let log = json!({"type":"response_item","payload":{
        "type":"function_call_output","output":"x".repeat(48 * 1024)
    }})
    .to_string();
    for _ in 0..=MAX_SNAPSHOT / log.len() {
        writeln!(first.file, "{log}")?;
    }
    // No signal warns the reader about the partial line. It must notice the append itself.
    let change = prompt(2, CHANGE);
    let (start, end) = change.split_at(change.find("JuniperDB").unwrap() + 4);
    first.file.write_all(start.as_bytes())?;
    let held = follower.wait(&db, ATLAS, 2, true).await?;
    assert!(held.answers.is_empty() && held.summary.is_empty());
    assert_eq!(held.evidence, atlas.evidence);
    assert_eq!(follower.wait(&db, &private_scope, 1, false).await?, private);
    drop(follower);

    let session = Session {
        project: ATLAS,
        id: &first.id,
        projectless: false,
    };
    let signal = json!({"hook_event_name":"UserPromptSubmit","turn_id":"turn-2",
        "session_id":first.id,"cwd":"/demo/Atlas","prompt":CHANGE})
    .to_string();
    let event = Action::Signal(signal.as_bytes(), AT.parse()?);
    session.apply(&db, event).await?;
    first.file.write_all(end.as_bytes())?;
    let mut restarted = Follower::start()?;
    let recovered = restarted.wait(&db, ATLAS, 3, false).await?;
    let decision = recovered
        .answers
        .iter()
        .find(|a| a.key == "database")
        .context("Missing decision")?;
    assert_eq!(decision.status, Status::Confirmed);
    assert_eq!(decision.value.as_deref(), Some("JuniperDB"));
    assert_eq!(decision.citations.len(), 1);
    let updated = recovered
        .evidence
        .iter()
        .find(|e| e.message.text == CHANGE)
        .context("Lost change")?;
    assert_eq!(decision.citations[0].source_id, updated.message.source_id);
    assert_eq!(updated.origin.conversation_id, first.id);
    assert_eq!(updated.origin.turn_id.as_deref(), Some("turn-2"));
    assert_eq!(updated.origin.message_id, "msg-2");
    assert!(recovered.evidence.contains(&initial.evidence[0]));
    let replayed = session.apply(&db, event).await?;
    assert_eq!((replayed.stored, replayed.missing), (2, 0));
    assert_eq!(replayed.offset as u64, first.file.metadata()?.len());
    assert_eq!(restarted.wait(&db, ATLAS, 3, false).await?, recovered);
    assert_eq!(
        restarted.wait(&db, &private_scope, 1, false).await?,
        private
    );
    // An invalid replacement cannot keep presenting a previously read
    // choice as current. Another conversation must continue independently.
    let original = fs::read(&personal.path)?;
    personal.file.set_len(0)?;
    personal.file.rewind()?;
    personal.file.write_all(b"{malformed header}\n")?;
    let invalid = restarted.wait(&db, &private_scope, 1, true).await?;
    assert!(invalid.answers.is_empty());
    assert_eq!(restarted.wait(&db, ATLAS, 3, false).await?, recovered);
    personal.file.set_len(0)?;
    personal.file.rewind()?;
    personal.file.write_all(&original)?;
    personal
        .file
        .write_all(prompt(2, "We changed the database to OceanDB.").as_bytes())?;
    let repaired = restarted.wait(&db, &private_scope, 2, false).await?;
    assert_eq!(repaired.answers[0].value.as_deref(), Some("OceanDB"));

    // A complete change can be waiting on storage with no advance signal.
    // Freeze the insert while permitting a fresh reader to check the old answer.
    let (mut client, connection) = Config::new()
        .host_path(&socket)
        .port(env::var("GM_PORT")?.parse()?)
        .dbname(&database)
        .user("gm_local")
        .connect(NoTls)
        .await?;
    tokio::spawn(connection);
    let gate = client.transaction().await?;
    gate.batch_execute("LOCK TABLE gm.sources IN SHARE MODE")
        .await?;
    personal.file.write_all(prompt(3, CHANGE).as_bytes())?;
    let blocked = timeout(Duration::from_secs(3), async {
        let waiting = "SELECT FROM pg_locks WHERE relation='gm.sources'::regclass
                       AND mode='RowExclusiveLock' AND NOT granted
                       AND pg_backend_pid() = ANY(pg_blocking_pids(pid))";
        while gate.query_opt(waiting, &[]).await?.is_none() {
            sleep(Duration::from_millis(40)).await;
        }
        db.recall(&private_scope, Lens::default()).await
    })
    .await
    .context("Waiting for the follower to reach the blocked insert")??;
    assert!(
        blocked.awaiting_transcript && blocked.answers.is_empty() && blocked.summary.is_empty()
    );
    assert_eq!(blocked.evidence, repaired.evidence);
    gate.rollback().await?;
    let delivered = restarted.wait(&db, &private_scope, 3, false).await?;
    assert_eq!(delivered.answers[0].value.as_deref(), Some("JuniperDB"));

    // A delayed conversation must not stall the next scan of unrelated files.
    let mut other = Fixture::new(&dir, "/demo/Personal", "I chose OakDB as the database.")?;
    let other_scope = format!("sim-{}", other.id);
    let before = restarted.wait(&db, &other_scope, 1, false).await?;
    assert_eq!(before.answers[0].value.as_deref(), Some("OakDB"));
    let gate = client.transaction().await?;
    // Keep the entire observation below the follower's five-second lock timeout.
    let progress = timeout(Duration::from_secs(3), async {
        gate.query_one(
            "SELECT 1 FROM gm.intake_sessions WHERE session_id=$1 FOR UPDATE",
            &[&personal.id],
        )
        .await?;
        personal
            .file
            .write_all(prompt(4, "We changed the database to MapleDB.").as_bytes())?;
        let waiting = "SELECT pid FROM pg_locks WHERE NOT granted
                       AND pg_backend_pid() = ANY(pg_blocking_pids(pid)) LIMIT 1";
        let waiter = loop {
            if let Some(row) = gate.query_opt(waiting, &[]).await? {
                break row.try_get::<_, i32>(0)?;
            }
            sleep(Duration::from_millis(40)).await;
        };
        // This append cannot be part of the scan that encountered the locked row.
        other
            .file
            .write_all(prompt(2, "We changed the database to PineDB.").as_bytes())?;
        let updated = restarted.wait(&db, &other_scope, 2, false).await?;
        let blocked: bool = gate
            .query_one(
                "SELECT pg_backend_pid() = ANY(pg_blocking_pids($1))",
                &[&waiter],
            )
            .await?
            .try_get(0)?;
        ensure!(
            blocked,
            "The original wait ended before the independent read"
        );
        Ok(updated)
    })
    .await;
    gate.rollback().await?;
    let updated = progress.context("Waiting for independent capture during a session lock")??;
    assert_eq!(updated.answers[0].status, Status::Confirmed);
    assert_eq!(updated.answers[0].value.as_deref(), Some("PineDB"));
    let released = restarted.wait(&db, &private_scope, 4, false).await?;
    assert_eq!(released.answers[0].value.as_deref(), Some("MapleDB"));

    // A reader can arrive after a write but before the next poll, even if
    // the watcher is offline. Preserve history without confirming stale data.
    drop(restarted);
    other
        .file
        .write_all(prompt(3, "We changed the database to FirDB.").as_bytes())?;
    let held = db.recall(&other_scope, Lens::default()).await?;
    assert!(held.awaiting_transcript && held.answers.is_empty() && held.summary.is_empty());
    assert_eq!(held.evidence, updated.evidence);
    let all = db.recall_all(Lens::default()).await?;
    assert!(
        all.iter()
            .any(|view| view.project == other_scope && view == &held)
    );
    assert!(
        all.iter()
            .any(|view| view.project == private_scope && view == &released)
    );
    let mut resumed = Follower::start()?;
    let refreshed = resumed.wait(&db, &other_scope, 3, false).await?;
    assert_eq!(refreshed.answers[0].value.as_deref(), Some("FirDB"));
    drop((resumed, other, personal, second, first));
    fs::remove_dir(dir)?;
    Ok(())
}
