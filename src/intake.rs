//! Local Codex rehearsal. The operator supplies fictional hook envelopes or a
//! complete synthetic transcript snapshot on stdin. No user files are opened.
mod deliveries;
mod edit;
mod exec_fixture;
mod follow;
mod hooks;
mod index;
mod privacy;
mod transcript;

use crate::store::{Store, valid_id};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
pub(crate) use follow::changed_groups;
pub use follow::follow_fixtures;
pub(crate) use privacy::permitted as permits_text;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncSeek, AsyncSeekExt};
use tokio_postgres::Transaction;

#[derive(Debug, thiserror::Error)]
#[error("Conflicting deliveries for one message. Check the original transcript.")]
struct Mismatch {
    source_id: String,
    on: NaiveDate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Prompt,
    Answer,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    Message {
        turn: String,
        part: Part,
        text: String,
        native_id: Option<String>,
        native_revision: Option<String>,
        ordinal: Option<u64>,
        sent_at: Option<DateTime<Utc>>,
    },
    Missing {
        turn: String,
        part: Part,
    },
    ExcludedPrompt {
        turn: String,
        native_id: String,
    },
    Excluded {
        turn: String,
        part: Part,
    },
    Interrupted {
        turn: String,
    },
    Ignore,
}

pub const MAX_SNAPSHOT: usize = 8 * 1024 * 1024;
pub const MAX_EVENT: usize = 64 * 1024;

/// The namespace is independent of the project in the source application.
/// Only configured fictional locations can supply a project identity.
pub struct Session<'a> {
    pub project: &'a str,
    pub id: &'a str,
    pub projectless: bool,
}

#[derive(Clone, Copy)]
pub enum Action<'a> {
    /// Compatibility alias for Signal. Hooks never supply evidence.
    Hook(&'a [u8], DateTime<Utc>),
    /// Signal a gap. The permitted message body must come from a transcript.
    Signal(&'a [u8], DateTime<Utc>),
    /// Reconcile a synthetic snapshot and require signal-only hooks.
    Follow(&'a [u8], DateTime<Utc>),
    Sync(&'a [u8], DateTime<Utc>),
    Pause,
    Resume(&'a [u8], DateTime<Utc>),
    Forget(&'a str),
    Status,
}

#[derive(Debug, Serialize)]
pub struct Status {
    pub hook_mode: Option<String>,
    pub paused: bool,
    pub offset: usize,
    pub partial: bool,
    pub stored: i64,
    pub filtered: i64,
    pub skipped: i64,
    pub forgotten: i64,
    pub missing: i64,
    pub interrupted: i64,
    pub conflicts: i64,
}

// Project names are display text. The trusted route supplies the stable ID
// separately, so unrelated conversations named Atlas cannot share a decision.
#[derive(Clone, Copy)]
struct FixtureProject {
    id: &'static str,
    name: &'static str,
}

const ATLAS: FixtureProject = FixtureProject {
    id: "atlas",
    name: "Atlas",
};

// Reserve each mapped group even before its first native session arrives.
const NATIVE_WORKSPACES: [(&str, Option<FixtureProject>); 4] = [
    ("work", Some(ATLAS)),
    (
        "atlas-west",
        Some(FixtureProject {
            id: "atlas-west",
            name: "Atlas",
        }),
    ),
    (
        "lantern",
        Some(FixtureProject {
            id: "lantern",
            name: "Lantern",
        }),
    ),
    ("personal", None),
];

// A private test profile can supply a native session. Its durable checkpoint
// uses a fictional namespace. Citations retain Codex's original UUID.
#[derive(Clone, Copy)]
struct ExecFixture<'a> {
    id: &'a str,
    generation: Option<uuid::Uuid>,
    inherited: Option<crate::model::HistoryBase>,
    fork: Option<crate::model::Fork>,
    cwd: &'a str,
    project: Option<FixtureProject>,
}

struct Cursor {
    conversation_id: String,
    edit: edit::Edit,
    generation: Option<uuid::Uuid>,
    inherited: Option<crate::model::HistoryBase>,
    fork: Option<crate::model::Fork>,
    project: Option<FixtureProject>,
    offset: usize,
    digest: Option<Vec<u8>>,
    active_turn: Option<String>,
    partial: bool,
    paused: bool,
    resume_after: Option<DateTime<Utc>>,
}

async fn hash_prefix(
    input: &mut (impl AsyncBufRead + Unpin),
    mut remaining: usize,
) -> Result<Sha256> {
    let mut digest = Sha256::new();
    while remaining > 0 {
        let bytes = input.fill_buf().await?;
        let n = remaining.min(bytes.len());
        ensure!(n > 0, "Transcript was shortened");
        digest.update(&bytes[..n]);
        input.consume(n);
        remaining -= n;
    }
    Ok(digest)
}

// Keep at most one bounded record in memory. Stop at the observed file
// length even if the writer keeps appending as we read.
async fn read_record(
    input: &mut (impl AsyncBufRead + Unpin),
    remaining: usize,
    chunk: &mut Vec<u8>,
) -> Result<()> {
    chunk.clear();
    let n = input
        .take(remaining.min(MAX_SNAPSHOT + 1) as u64)
        .read_until(b'\n', chunk)
        .await?;
    ensure!(n > 0, "Transcript was shortened");
    ensure!(n <= MAX_SNAPSHOT, "Transcript record exceeds the lab limit");
    Ok(())
}

impl Session<'_> {
    fn cwd(&self) -> &'static str {
        if self.projectless {
            "/demo/Personal"
        } else {
            "/demo/Atlas"
        }
    }

    pub async fn apply(&self, db: &Store, action: Action<'_>) -> Result<Status> {
        if !matches!(action, Action::Status | Action::Forget(_)) {
            ensure!(
                !self.id.starts_with("fiction-exec-"),
                "Native checkpoints are maintained by the isolated fixture reader"
            );
            // The first writer cannot reserve another fixture's group. The
            // trusted watcher maps workspaces in follow::ingest. Stdin can
            // supply only Atlas or its own unassigned conversation.
            let allowed = match self.project.strip_prefix("sim-") {
                Some(id) if id.starts_with("fiction-") => self.projectless && id == self.id,
                Some(id)
                    if NATIVE_WORKSPACES
                        .iter()
                        .any(|(_, p)| p.is_some_and(|route| route.id == id)) =>
                {
                    id == ATLAS.id && !self.projectless
                }
                _ => true,
            };
            ensure!(allowed, "This reading scope belongs to a different fixture");
        }
        self.apply_source(db, action, None, None).await
    }

    async fn apply_source(
        &self,
        db: &Store,
        action: Action<'_>,
        exec: Option<ExecFixture<'_>>,
        mut file: Option<follow::Fixture>,
    ) -> Result<Status> {
        valid_id(self.project)?;
        valid_id(self.id)?;
        ensure!(
            self.project.starts_with("sim-")
                && self.project.len() > 4
                && self.id.starts_with("fiction-")
                && self.id.len() > 8,
            "Only sim- projects and fiction- sessions are supported"
        );
        let generation = exec
            .and_then(|fixture| fixture.generation)
            .map(|id| id.to_string());
        let mut client = db.client().await?;
        let tx = client.transaction().await?;
        if !matches!(
            action,
            Action::Status | Action::Forget(_) | Action::Resume(..)
        ) {
            let created = tx
                .execute(
                    "INSERT INTO gm.intake_sessions(session_id,project,projectless)
               VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
                    &[&self.id, &self.project, &self.projectless],
                )
                .await?;
            if created != 0 {
                // Only new bindings need a namespace lock. Personal sessions
                // have their own scope. Synthetic project inputs always mean
                // Atlas, so only its native group can share that source.
                tx.execute(
                    "SELECT pg_advisory_xact_lock(hashtextextended($1,270030))",
                    &[&self.project],
                )
                .await?;
                ensure!(
                    tx.query_opt(
                        "SELECT 1 FROM gm.intake_sessions
                    WHERE project=$1 AND session_id<>$2 AND (
                        projectless OR $3 OR (project<>'sim-atlas'
                           AND starts_with(session_id,'fiction-exec-')<>$4))
                    LIMIT 1",
                        &[&self.project, &self.id, &self.projectless, &exec.is_some()]
                    )
                    .await?
                    .is_none(),
                    "The reading scope is bound to another conversation or project"
                );
            }
        }
        // Once a verified file has an unread suffix, another client must not
        // be told that the previous answer is current while we scan or wait
        // on a write. Publish only the gap. A crash leaves a recoverable hold.
        let tx = if let (Some(file), Action::Follow(_, at)) = (&file, action) {
            let len = i64::try_from(file.len())?;
            let changed = tx
                .execute(
                    "UPDATE gm.intake_sessions SET partial=true,
                     routing_hold=(native_generation IS DISTINCT FROM $6),
                     partial_since=COALESCE(partial_since,$4),hook_mode='signal'
                 WHERE session_id=$1 AND project=$2 AND projectless=$3
                   AND (cursor_bytes<$5 OR native_generation IS DISTINCT FROM $6) AND NOT partial",
                    &[
                        &self.id,
                        &self.project,
                        &self.projectless,
                        &at.date_naive(),
                        &len,
                        &generation,
                    ],
                )
                .await?;
            // An earlier follower may have waited for a newer one. Never
            // reopen its completed checkpoint using a stale file selection.
            if changed > 0 {
                file.verify_selection().await?;
            }
            tx.commit().await?;
            client.transaction().await?
        } else {
            tx
        };
        // Serialize only this session. A message, exclusion and cursor commit
        // together. Failure rolls back the entire input batch.
        let row = tx.query_opt("SELECT cursor_bytes,prefix_digest,active_turn,partial,paused,resume_after,hook_mode,
              native_generation, inherited_digest, routing_hold,pending_edit
            FROM gm.intake_sessions WHERE session_id=$1 AND project=$2 AND projectless=$3 FOR UPDATE",
            &[&self.id,&self.project,&self.projectless]).await?
            .ok_or_else(||anyhow::anyhow!("No matching fictional session"))?;
        let existing_generation: Option<String> = row.try_get(7)?;
        // Inspecting or forgetting an admitted message does not select a file.
        let switching = !matches!(action, Action::Status | Action::Forget(_))
            && existing_generation != generation;
        ensure!(!switching || generation.is_some(), "Missing native version");
        let mut state = Cursor {
            edit: edit::Edit::new(row.try_get(8)?, row.try_get(10)?),
            generation: None,
            inherited: None,
            fork: exec.and_then(|source| source.fork),
            conversation_id: exec.map_or(self.id, |source| source.id).to_owned(),
            project: exec.map_or((!self.projectless).then_some(ATLAS), |source| {
                source.project
            }),
            offset: usize::try_from(row.try_get::<_, i64>(0)?)?,
            digest: row.try_get(1)?,
            active_turn: row.try_get(2)?,
            partial: row.try_get::<_, bool>(3)?
                && !(file.is_some() && row.try_get::<_, bool>(9)?),
            paused: row.try_get(4)?,
            resume_after: row.try_get(5)?,
        };
        let seen = match action {
            Action::Sync(_, at) | Action::Follow(_, at) | Action::Resume(_, at) => {
                Some(at.date_naive())
            }
            _ => None,
        };
        let mut hook_mode: Option<String> = row.try_get(6)?;
        // Upgrade legacy text-bearing hook sessions under the same lock.
        // Both command names now accept only signals on the intake path.
        if matches!(
            action,
            Action::Hook(..) | Action::Signal(..) | Action::Follow(..)
        ) && hook_mode.as_deref() != Some("signal")
        {
            tx.execute(
                "UPDATE gm.intake_sessions SET hook_mode='signal' WHERE session_id=$1",
                &[&self.id],
            )
            .await?;
            hook_mode = Some("signal".into());
        }
        tx.batch_execute("SAVEPOINT incoming").await?;
        let mut observed = None;
        let outcome: Result<()> = async {
            match action {
                Action::Hook(bytes, at) | Action::Signal(bytes, at) => {
                    let event = hooks::parse(bytes, self.id, self.cwd())?;
                    self.apply_event(&tx, &state, event, at).await?;
                }
                Action::Sync(bytes, at) | Action::Follow(bytes, at) | Action::Resume(bytes, at) => {
                    let resuming = matches!(action, Action::Resume(..));
                    ensure!(!resuming || state.paused, "The session is not paused");
                    if let Some(file) = &mut file {
                        if let Some(fixture) = exec
                            && generation.is_some()
                        {
                            file.prepare(
                                self,
                                &tx,
                                &mut state,
                                fixture,
                                at,
                                switching.then_some(existing_generation.as_deref()),
                            )
                            .await?;
                        }
                        let len = usize::try_from(file.len())?;
                        observed = Some(
                            self.reconcile(&tx, &mut state, &mut file.reader, len, at, exec)
                                .await?,
                        );
                        if generation.is_some() {
                            self.finish_edit(&tx, &mut state.edit, switching).await?;
                        }
                    } else {
                        ensure!(
                            bytes.len() <= MAX_SNAPSHOT,
                            "Snapshot exceeds the fictional lab limit"
                        );
                        self.reconcile(
                            &tx,
                            &mut state,
                            std::io::Cursor::new(bytes),
                            bytes.len(),
                            at,
                            exec,
                        )
                        .await?;
                    }
                    if resuming {
                        ensure!(
                            state.offset > 0 && !state.partial,
                            "Resume needs a complete transcript boundary"
                        );
                        ensure!(
                            state.resume_after.is_none_or(|prior| at >= prior),
                            "Clock moved before the last resume"
                        );
                        state.resume_after = Some(at);
                        state.paused = false;
                    }
                }
                Action::Pause => state.paused = true,
                Action::Forget(id) => self.forget(&tx, id).await?,
                Action::Status => {}
            }
            Ok(())
        }
        .await;
        if let Err(error) = outcome {
            if let Some(mismatch) = error.downcast_ref::<Mismatch>() {
                // Reject every message in this batch. Preserve only a marker
                // against an already stored source so stale answers are held.
                tx.batch_execute("ROLLBACK TO SAVEPOINT incoming").await?;
                tx.execute(
                    "UPDATE gm.intake_slots SET conflict_since=COALESCE(conflict_since,$3)
                    WHERE session_id=$1 AND source_id=$2 AND state IN ('stored','forgotten')",
                    &[&self.id, &mismatch.source_id, &mismatch.on],
                )
                .await?;
                tx.commit().await?;
            } else if file.is_none() && matches!(action, Action::Follow(..)) {
                // File scans check the failed version under lock in follow.rs.
                // Preserve a gap without preserving any bytes of the failed batch.
                tx.batch_execute("ROLLBACK TO SAVEPOINT incoming").await?;
                tx.execute(
                    "UPDATE gm.intake_sessions SET partial=true,
                        partial_since=COALESCE(partial_since,$2) WHERE session_id=$1",
                    &[&self.id, &seen],
                )
                .await?;
                tx.commit().await?;
            }
            return Err(error);
        }
        // An append can leave a verified checkpoint. Keep answers withheld
        // until the next scan consumes the additional bytes.
        if let Some(file) = &mut file {
            file.verify_selection().await?;
            state.partial |= file
                .verify_append(observed.context("Missing transcript digest")?)
                .await?;
        }
        if matches!(
            action,
            Action::Sync(..) | Action::Follow(..) | Action::Resume(..) | Action::Pause
        ) {
            // Bind the metadata we actually processed, never a later append.
            let watched = file.as_ref().map(follow::Fixture::checkpoint).transpose()?;
            tx.execute(
                "UPDATE gm.intake_sessions SET cursor_bytes=$2,prefix_digest=$3,
                active_turn=$4,partial=$5,paused=$6,resume_after=$7,
                partial_since=CASE WHEN $5 THEN COALESCE(partial_since,$8::date) END,
                native_generation=$9,inherited_digest=$10,routing_hold=false,pending_edit=$11,
                watched_version=COALESCE($12,watched_version)
                WHERE session_id=$1",
                &[
                    &self.id,
                    &(state.offset as i64),
                    &state.digest,
                    &state.active_turn,
                    &state.partial,
                    &state.paused,
                    &state.resume_after,
                    &seen,
                    &generation,
                    &state.edit.digest,
                    &state.edit.pending,
                    &watched,
                ],
            )
            .await?;
        }
        let counts = tx
            .query_one(
                "SELECT
            count(*) FILTER(WHERE state='stored'),count(*) FILTER(WHERE state='filtered'),
            count(*) FILTER(WHERE state='paused'),count(*) FILTER(WHERE state='forgotten'),
            count(*) FILTER(WHERE state='missing'),count(*) FILTER(WHERE state='interrupted'),
            count(conflict_since)
            FROM gm.intake_slots WHERE session_id=$1",
                &[&self.id],
            )
            .await?;
        let status = Status {
            hook_mode,
            paused: state.paused,
            partial: state.partial,
            offset: state.offset,
            stored: counts.try_get(0)?,
            filtered: counts.try_get(1)?,
            skipped: counts.try_get(2)?,
            forgotten: counts.try_get(3)?,
            missing: counts.try_get(4)?,
            interrupted: counts.try_get(5)?,
            conflicts: counts.try_get(6)?,
        };
        tx.commit().await?;
        Ok(status)
    }

    async fn reconcile(
        &self,
        tx: &Transaction<'_>,
        state: &mut Cursor,
        mut input: impl AsyncBufRead + AsyncSeek + Unpin,
        len: usize,
        at: DateTime<Utc>,
        exec: Option<ExecFixture<'_>>,
    ) -> Result<Sha256> {
        state.generation = exec.and_then(|fixture| fixture.generation);
        state.inherited = exec.and_then(|fixture| fixture.inherited);
        let parse = |chunk: &[u8], first, turn: &mut Option<String>, ordinal: Option<&mut u64>| {
            match exec {
                Some(source) => exec_fixture::parse(chunk, source, first, turn, ordinal),
                None => transcript::parse(chunk, self.id, self.cwd(), first, turn),
            }
        };
        ensure!((1..=9999).contains(&at.year()), "Unsupported receipt date");
        ensure!(len >= state.offset, "Transcript was shortened");
        let mut digest = hash_prefix(&mut input, state.offset).await?;
        if let Some(prior) = &state.digest {
            ensure!(
                digest.clone().finalize().as_slice() == prior.as_slice(),
                "Transcript prefix changed"
            );
        }
        // Re-sending just the old prefix cannot close a previously observed gap.
        if state.partial && len == state.offset {
            return Ok(digest);
        }
        let mut chunk = Vec::new();
        // A legacy hook or repeated delivery can dispute an earlier turn.
        // Recheck only disputed messages within the verified original bytes.
        // The normal path still parses just the suffix.
        if state.offset > 0 && !state.paused {
            let disputed = tx
                .query(
                    "SELECT turn_id,part FROM gm.intake_slots
                 WHERE session_id=$1 AND conflict_since IS NOT NULL",
                    &[&self.id],
                )
                .await?;
            if !disputed.is_empty() {
                let mut turns = std::collections::HashSet::new();
                for row in &disputed {
                    turns.insert((row.try_get::<_, &str>(0)?, row.try_get::<_, &str>(1)?));
                }
                let mut active = None;
                input.rewind().await?;
                let mut offset = 0;
                while offset < state.offset {
                    read_record(&mut input, state.offset - offset, &mut chunk).await?;
                    ensure!(chunk.ends_with(b"\n"), "Invalid checkpoint boundary");
                    let event = parse(&chunk, offset == 0, &mut active, None)?;
                    offset += chunk.len();
                    if let Event::Message { turn, part, .. } = &event
                        && turns.contains(&(turn.as_str(), part.key()))
                    {
                        self.apply_event(tx, state, event, at).await?;
                    }
                }
            }
        }
        state.partial = false;
        while state.offset < len {
            read_record(&mut input, len - state.offset, &mut chunk).await?;
            if !chunk.ends_with(b"\n") {
                state.partial = true;
                break;
            }
            let event = parse(
                &chunk,
                state.offset == 0,
                &mut state.active_turn,
                state.edit.ordinal.as_mut(),
            )?;
            state.edit.observe(&event);
            // The native position includes the whole record, up to the next byte.
            state.offset += chunk.len();
            self.apply_event(tx, state, event, at).await?;
            digest.update(&chunk);
        }
        if state.offset > 0 {
            state.digest = Some(digest.clone().finalize().to_vec());
        }
        // The durable cursor covers whole records. The file comparison
        // also covers a partial last record, without retaining its text.
        if state.partial {
            digest.update(&chunk);
        }
        Ok(digest)
    }
}
