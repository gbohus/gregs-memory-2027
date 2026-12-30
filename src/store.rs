//! One local operator, project-scoped sources and a durable background queue.
//! A committed receipt guarantees storage. Claims become available separately.
use crate::{extract::extract, model::*, resolve::resolve_visible};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    env,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Notify, Semaphore};
use tokio_postgres::{Client, Config, GenericClient, NoTls, Row, Transaction, types::Json};

const SCHEMA: &str = include_str!("../sql/001_lab.sql");
// Includes the version of the replacement links derived from those claims.
pub(crate) const EXTRACTOR: i32 = 10;
// Discover visible work and unfinished conversations, including those that
// have not yielded their first message. A withdrawn origin alone is hidden.
const PERSONAL_SCOPES: &str = "SELECT project, count(source_id) FROM (
     SELECT project,source_id FROM gm.origins WHERE revoked_at IS NULL AND forgotten_at IS NULL
     UNION ALL SELECT i.project,NULL FROM gm.intake_sessions i
     WHERE i.paused OR i.partial OR EXISTS (
       SELECT FROM gm.intake_slots s WHERE s.session_id=i.session_id
       AND (s.state IN ('missing','filtered','paused') OR
            (s.conflict_since IS NOT NULL AND s.state='stored' AND EXISTS (
               SELECT FROM gm.origins o WHERE o.project=i.project AND o.source_id=s.source_id
                 AND o.revoked_at IS NULL AND o.forgotten_at IS NULL))))
     ) scopes GROUP BY project ORDER BY project";

#[derive(Debug, thiserror::Error)]
pub enum LabError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("{0}")]
    Conflict(&'static str),
    #[error("This source is unavailable.")]
    Unavailable,
    #[error("No such task in this project.")]
    NoTask,
}

#[derive(Clone)]
pub struct Store {
    config: Config,
    limit: Arc<Semaphore>,
    wake: Arc<Notify>,
}

#[derive(Debug, Serialize)]
pub struct Receipt {
    pub status: String,
    pub source_id: String,
    pub revision: i32,
}

/// Internal reading groups for MCP conversations that have no project.
/// The digest is generated from the verified conversation address.
pub fn projectless_group(id: &str) -> bool {
    id.strip_prefix("mcp-chat-").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    })
}

pub fn valid_id(id: &str) -> Result<()> {
    if !(1..=96).contains(&id.len())
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err(LabError::Invalid(
            "Use 1 to 96 letters, digits, dots, underscores or hyphens for an ID.",
        )
        .into());
    }
    Ok(())
}

fn valid_date(date: NaiveDate) -> bool {
    (1..=9999).contains(&date.year())
}

fn validate(input: &Capture) -> Result<()> {
    let m = &input.message;
    for id in [&input.request_id, &m.project, &m.source_id] {
        valid_id(id)?;
    }
    if m.revision < 1 {
        return Err(LabError::Invalid("Revision must be positive.").into());
    }
    if m.speaker.trim().is_empty()
        || m.speaker.len() > 80
        || m.speaker.chars().any(char::is_control)
    {
        return Err(LabError::Invalid("Provide a speaker name up to 80 bytes.").into());
    }
    if m.text.trim().is_empty() || m.text.len() > 8000 || m.text.contains('\0') {
        return Err(LabError::Invalid("Provide a message up to 8,000 bytes.").into());
    }
    if m.said_on > m.learned_on || !valid_date(m.said_on) || !valid_date(m.learned_on) {
        return Err(
            LabError::Invalid("The date learned must be on or after the message date.").into(),
        );
    }
    Ok(())
}

impl Role {
    fn label(self) -> &'static str {
        match self {
            Role::Lead => "lead",
            Role::Participant => "participant",
            Role::Agent => "agent",
        }
    }
}

pub(crate) fn read_source(row: &Row) -> Result<Message> {
    Ok(Message {
        project: row.try_get("project")?,
        source_id: row.try_get("source_id")?,
        revision: row.try_get("revision")?,
        speaker: row.try_get("speaker")?,
        role: match row.try_get("role")? {
            "lead" => Role::Lead,
            "participant" => Role::Participant,
            "agent" => Role::Agent,
            _ => anyhow::bail!("Invalid stored role"),
        },
        text: row.try_get("body")?,
        said_on: row.try_get("said_on")?,
        learned_on: row.try_get("learned_on")?,
    })
}

impl Store {
    pub async fn connect() -> Result<Self> {
        let socket = PathBuf::from(
            env::var_os("GM_SOCKET")
                .context("Use ./scripts/lab gm to select the private socket")?,
        );
        let info = socket.symlink_metadata()?;
        ensure!(
            socket.is_absolute() && info.is_dir() && info.permissions().mode() & 0o077 == 0,
            "Expected a private local socket directory"
        );
        let database = env::var("GM_DATABASE")?;
        ensure!(
            database == "gm27_lab"
                || database
                    .strip_prefix("gm27_test_")
                    .is_some_and(|suffix| !suffix.is_empty()
                        && suffix.len() <= 48
                        && suffix
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'_')),
            "Expected the local lab or a temporary test database"
        );
        let mut config = Config::new();
        config
            .host_path(socket)
            .port(
                env::var("GM_PORT")
                    .unwrap_or_else(|_| "57327".into())
                    .parse()?,
            )
            .dbname(&database)
            .user("gm_local")
            .application_name("gm27")
            .connect_timeout(Duration::from_secs(4))
            .options("-c statement_timeout=10000 -c lock_timeout=5000 -c search_path=pg_catalog");
        let store = Self {
            config,
            limit: Arc::new(Semaphore::new(24)),
            wake: Arc::new(Notify::new()),
        };
        let db = store.client().await?;
        let ok: bool = db
            .query_one(
                "SELECT current_database()::text = $1 AND inet_server_addr() IS NULL AND
             current_setting('listen_addresses') = '' AND current_user = 'gm_local' AND
             current_setting('fsync') = 'on' AND current_setting('synchronous_commit') = 'on'
             AND current_setting('full_page_writes') = 'on'",
                &[&database],
            )
            .await?
            .get(0);
        ensure!(ok, "Unexpected database or durability configuration");
        Ok(store)
    }

    pub(crate) async fn client(&self) -> Result<Client> {
        let permit = self.limit.clone().acquire_owned().await?;
        let (client, mut connection) = self.config.connect(NoTls).await?;
        let wake = self.wake.clone();
        tokio::spawn(async move {
            let _permit = permit;
            while let Some(msg) = std::future::poll_fn(|cx| connection.poll_message(cx)).await {
                match msg {
                    Ok(tokio_postgres::AsyncMessage::Notification(n))
                        if n.channel() == "gm_pending" =>
                    {
                        wake.notify_one()
                    }
                    Err(_) => {
                        eprintln!("PostgreSQL connection closed unexpectedly.");
                        break;
                    }
                    _ => {}
                }
            }
        });
        Ok(client)
    }

    pub async fn init(&self) -> Result<()> {
        let mut db = self.client().await?;
        let tx = db.transaction().await?;
        tx.batch_execute(SCHEMA).await?;
        tx.batch_execute(include_str!("../sql/002_locations.sql"))
            .await?;
        tx.batch_execute(include_str!("../sql/003_handoffs.sql"))
            .await?;
        tx.batch_execute(include_str!("../sql/004_intake.sql"))
            .await?;
        tx.batch_execute(include_str!("../sql/005_retention.sql"))
            .await?;
        let backfill: bool = tx
            .query_one("SELECT to_regclass('gm.claim_links') IS NULL", &[])
            .await?
            .get(0);
        tx.batch_execute(include_str!("../sql/006_claim_links.sql"))
            .await?;
        crate::graph::retire_misattributed(&tx).await?;
        // Rebuild from the original messages when interpretation changes. Never
        // expose a result from an earlier parser while a repair is pending.
        tx.execute(
            "UPDATE gm.sources s SET state='pending',claims=NULL,processed_at=NULL,extractor_version=NULL
             FROM gm.origins o WHERE s.project=o.project AND s.source_id=o.source_id
               AND o.revoked_at IS NULL AND s.extractor_version < $1", &[&EXTRACTOR]).await?;
        if backfill {
            for row in tx
                .query(
                    "SELECT DISTINCT project FROM gm.sources ORDER BY project",
                    &[],
                )
                .await?
            {
                crate::graph::refresh(&tx, row.try_get(0)?).await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn projects(&self) -> Result<Vec<String>> {
        let db = self.client().await?;
        let rows = db.query(PERSONAL_SCOPES, &[]).await?;
        Ok(rows.iter().map(|row| row.get(0)).collect())
    }

    pub async fn capture(&self, input: Capture) -> Result<Receipt> {
        let mut receipts = self.capture_batch(&[input]).await?;
        Ok(receipts.remove(0))
    }

    // Seed a fictional project in a single transaction.
    pub(crate) async fn capture_batch(&self, inputs: &[Capture]) -> Result<Vec<Receipt>> {
        self.queue(inputs, None).await
    }

    pub(crate) async fn queue(
        &self,
        inputs: &[Capture],
        quote: Option<(&str, &Origin, NaiveDate)>,
    ) -> Result<Vec<Receipt>> {
        if inputs.iter().any(|c| c.message.project.starts_with("sim-")) {
            return Err(LabError::Invalid("Use the fictional intake for this project.").into());
        }
        if inputs.iter().any(|c| projectless_group(&c.message.project)) {
            return Err(LabError::Invalid(
                "This conversation group is reserved for MCP replies without a project.",
            )
            .into());
        }
        self.persist(inputs, quote).await
    }

    // Only the unbound MCP writer can address an unassigned conversation.
    // A reader can use its group like any other, never as a writable project.
    pub(crate) async fn capture_personal_reply(&self, input: Capture) -> Result<Receipt> {
        let message = &input.message;
        if message.role != Role::Agent
            || message.speaker != "Assistant"
            || message.revision != 1
            || !input.origin.as_ref().is_some_and(|origin| {
                origin.workspace_id == "fictional-mcp"
                    && origin.actor_id.as_deref() == Some("assistant")
                    && origin.project_id.is_none()
                    && origin.project.is_none()
                    && message.project == crate::mcp::personal_scope(&origin.conversation_id)
            })
        {
            return Err(LabError::Invalid("Invalid conversation reply.").into());
        }
        Ok(self.persist(&[input], None).await?.remove(0))
    }

    async fn persist(
        &self,
        inputs: &[Capture],
        quote: Option<(&str, &Origin, NaiveDate)>,
    ) -> Result<Vec<Receipt>> {
        let mut db = self.client().await?;
        let tx = db.transaction().await?;
        let mut receipts = Vec::with_capacity(inputs.len());
        for input in inputs {
            receipts.push(insert_source(&tx, input).await?);
        }
        if let Some((source, location, day)) = quote {
            let original = inputs
                .iter()
                .find(|c| c.message.source_id == source)
                .ok_or(LabError::Unavailable)?;
            crate::provenance::reference(&tx, original, location, day).await?;
        }
        tx.commit().await?;
        self.wake.notify_one();
        Ok(receipts)
    }

    pub async fn revoke(&self, project: &str, source: &str) -> Result<bool> {
        valid_id(project)?;
        valid_id(source)?;
        let mut db = self.client().await?;
        let tx = db.transaction().await?;
        // Serialize withdrawal with an arriving final reply. A reply can
        // repeat its parent prompt. Hiding only the reply leaves the prompt.
        tx.query_opt(
            "SELECT i.session_id FROM gm.intake_sessions i
              JOIN gm.intake_slots s USING(session_id)
              WHERE i.project=$1 AND s.source_id=$2 FOR UPDATE OF i",
            &[&project, &source],
        )
        .await?;
        let count = tx
            .execute(
                "UPDATE gm.origins SET revoked_at = COALESCE(revoked_at,clock_timestamp())
             WHERE project=$1 AND (source_id=$2 OR source_id IN (
                 SELECT a.source_id FROM gm.intake_slots p
                 JOIN gm.intake_slots a USING(session_id,turn_id)
                 JOIN gm.intake_sessions i USING(session_id)
                 WHERE i.project=$1 AND p.source_id=$2 AND p.part='prompt' AND a.part='answer'))",
                &[&project, &source],
            )
            .await?;
        // This may withdraw the last queued item in a batch. Do not rely
        // on the worker waking again to finish the remaining visible links.
        if count > 0 {
            crate::graph::refresh(&tx, project).await?;
        }
        tx.commit().await?;
        Ok(count > 0)
    }

    pub async fn process_one(&self) -> Result<bool> {
        let mut db = self.client().await?;
        let tx = db.transaction().await?;
        // The row lock is also the work lease. A crash rolls back the result and
        // releases the lock. Other workers can claim other rows in the meantime.
        let row = tx
            .query_opt(
                "SELECT s.*,o.speaker,o.role,
                    CASE WHEN i.session_id IS NOT NULL
                         THEN COALESCE(l.location->>'project','') END AS intake_project
             FROM gm.sources s JOIN gm.origins o USING(project,source_id)
             LEFT JOIN gm.intake_slots slot ON slot.source_id=s.source_id
             LEFT JOIN gm.intake_sessions i ON i.session_id=slot.session_id AND i.project=s.project
             LEFT JOIN gm.locations l ON l.project=i.project AND l.source_id=s.source_id AND l.revision IS NULL
             WHERE s.state='pending' AND o.revoked_at IS NULL
             ORDER BY s.recorded_at,s.project,s.source_id,s.revision LIMIT 1
             FOR UPDATE OF s SKIP LOCKED",
                &[],
            )
            .await?;
        let Some(row) = row else { return Ok(false) };
        let m = read_source(&row)?;
        let mut message = m.clone();
        // Only the trusted fixture supplies a display name. The lab
        // namespace still governs storage and access.
        if let Some(label) = row.try_get::<_, Option<String>>("intake_project")? {
            message.project = label;
        }
        let result = tokio::task::spawn_blocking(move || extract(&message)).await;
        let state = if result.is_ok() { "ready" } else { "failed" };
        let claims = result.ok().map(Json);
        tx.execute(
            "UPDATE gm.sources SET state=$4,claims=$5,processed_at=clock_timestamp(),extractor_version=$6
             WHERE project=$1 AND source_id=$2 AND revision=$3",
            &[&m.project,&m.source_id,&m.revision,&state,&claims,&EXTRACTOR]).await?;
        crate::graph::refresh(&tx, &m.project).await?;
        tx.commit().await?;
        Ok(true)
    }

    pub async fn drain(&self) -> Result<usize> {
        let mut count = 0;
        while self.process_one().await? {
            count += 1;
        }
        Ok(count)
    }

    pub async fn worker(&self) {
        let mut listener: Option<Client> = None;
        loop {
            // Subscribe before inspecting the queue. Notifications contain no
            // evidence. Rows are durable and remain the only source of work.
            if listener.as_ref().is_none_or(Client::is_closed) {
                listener = match self.client().await {
                    Ok(c) if c.batch_execute("LISTEN gm_pending").await.is_ok() => Some(c),
                    _ => None,
                };
            }
            match self.process_one().await {
                Ok(true) => continue,
                Err(_) => eprintln!("Worker unavailable. Pending evidence will be retried."),
                Ok(false) => {}
            }
            // Recheck even if the listener drops or a notification was missed.
            let _ = tokio::time::timeout(Duration::from_secs(3), self.wake.notified()).await;
        }
    }

    pub async fn recall(&self, project: &str, lens: Lens) -> Result<Snapshot> {
        let mut db = self.client().await?;
        let tx = db
            .build_transaction()
            .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        let result = snapshot(&tx, project, lens).await?;
        tx.commit().await?;
        Ok(result)
    }

    /// One consistent read across personal work. Resolve choices, revisions
    /// and coverage in their original groups, even for identical source IDs.
    pub async fn recall_all(&self, lens: Lens) -> Result<Vec<Snapshot>> {
        validate_lens(&lens)?;
        let mut db = self.client().await?;
        let tx = db
            .build_transaction()
            .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        let rows = tx.query(PERSONAL_SCOPES, &[]).await?;
        let mut groups = Vec::new();
        // A nonmatching group can still carry a warning about pending work.
        // Limit the raw rows held while decoding. Each group stays intact
        // even if a single project alone exceeds the usual source budget.
        let mut batch = Vec::new();
        const SOURCES: i64 = 128;
        let mut remaining = SOURCES;
        for row in &rows {
            let size = row.try_get::<_, i64>(1)?.max(1);
            if !batch.is_empty() && size > remaining {
                groups.extend(snapshots(&tx, &batch, &lens).await?);
                batch.clear();
                remaining = SOURCES;
            }
            batch.push(row.try_get(0)?);
            remaining -= size;
        }
        if !batch.is_empty() {
            groups.extend(snapshots(&tx, &batch, &lens).await?);
        }
        groups.retain(|view| {
            !view.evidence.is_empty()
                || view.pending > 0
                || view.failed > 0
                || view.awaiting_transcript
                || view.excluded
        });
        tx.commit().await?;
        Ok(groups)
    }

    pub async fn recall_view(
        &self,
        project: Option<&str>,
        lens: Lens,
    ) -> Result<serde_json::Value> {
        Ok(match project {
            Some(id) => serde_json::to_value(self.recall(id, lens).await?)?,
            None => serde_json::json!({"scope":"all","projects":self.recall_all(lens).await?}),
        })
    }
}

pub(crate) async fn insert_source(tx: &Transaction<'_>, input: &Capture) -> Result<Receipt> {
    insert_revision(tx, input, false).await
}

// Only the intake reconciler may attach the original timestamp to a dormant
// turn. It cannot change the words, speaker, role, visibility or access.
pub(crate) async fn correct_intake_date(tx: &Transaction<'_>, input: &Capture) -> Result<Receipt> {
    let m = &input.message;
    ensure!(
        m.project.starts_with("sim-") && m.revision == 2 && input.origin.is_none(),
        "An intake date correction needs the original turn"
    );
    let original: bool = tx.query_one(
        "SELECT EXISTS (SELECT FROM gm.intake_sessions i JOIN gm.intake_slots k USING(session_id)
            JOIN gm.sources s ON (s.project,s.source_id)=(i.project,k.source_id)
            WHERE i.project=$1 AND k.source_id=$2 AND k.state IN ('stored','forgotten')
             AND s.revision=1 AND s.body=$3 AND s.said_on <> $4)",
        &[&m.project,&m.source_id,&m.text,&m.said_on]).await?.get(0);
    ensure!(
        original,
        "An intake date correction needs an unchanged original"
    );
    insert_revision(tx, input, true).await
}

async fn insert_revision(
    tx: &Transaction<'_>,
    input: &Capture,
    date_only: bool,
) -> Result<Receipt> {
    validate(input)?;
    let m = &input.message;
    let role = m.role.label();
    // One lock per origin. Different origins can be written in parallel.
    tx.execute(
        "INSERT INTO gm.origins (project,source_id,speaker,role) VALUES ($1,$2,$3,$4)
         ON CONFLICT DO NOTHING",
        &[&m.project, &m.source_id, &m.speaker, &role],
    )
    .await?;
    let origin = tx
        .query_one(
            "SELECT revoked_at IS NULL AND (forgotten_at IS NULL OR $5), speaker=$3 AND role=$4
         FROM gm.origins WHERE project=$1 AND source_id=$2 FOR UPDATE",
            &[&m.project, &m.source_id, &m.speaker, &role, &date_only],
        )
        .await?;
    if !origin.get::<_, bool>(0) {
        return Err(LabError::Unavailable.into());
    }
    if !origin.get::<_, bool>(1) {
        return Err(LabError::Conflict("A revision cannot change its speaker or role.").into());
    }
    crate::provenance::bind(tx, input).await?;
    let inserted = tx
        .execute(
            "INSERT INTO gm.sources(project,source_id,revision,said_on,learned_on,body)
         VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",
            &[
                &m.project,
                &m.source_id,
                &m.revision,
                &m.said_on,
                &m.learned_on,
                &m.text,
            ],
        )
        .await?;
    if inserted == 0 {
        let same: bool = tx
            .query_one(
                "SELECT said_on=$4 AND learned_on=$5 AND body=$6 FROM gm.sources
             WHERE project=$1 AND source_id=$2 AND revision=$3",
                &[
                    &m.project,
                    &m.source_id,
                    &m.revision,
                    &m.said_on,
                    &m.learned_on,
                    &m.text,
                ],
            )
            .await?
            .get(0);
        if !same {
            return Err(LabError::Conflict(
                "This revision already exists with different content. Refresh before editing.",
            )
            .into());
        }
    }
    let recorded = tx
        .execute(
            "INSERT INTO gm.requests(project,request_id,source_id,revision)
         VALUES($1,$2,$3,$4) ON CONFLICT DO NOTHING",
            &[&m.project, &input.request_id, &m.source_id, &m.revision],
        )
        .await?;
    let status = if recorded == 0 {
        let matches: bool = tx
            .query_one(
                "SELECT source_id=$3 AND revision=$4 FROM gm.requests
             WHERE project=$1 AND request_id=$2",
                &[&m.project, &input.request_id, &m.source_id, &m.revision],
            )
            .await?
            .get(0);
        if !matches {
            return Err(
                LabError::Conflict("Request ID already used for different evidence.").into(),
            );
        }
        "replayed"
    } else if inserted == 0 {
        "duplicate"
    } else {
        tx.batch_execute("NOTIFY gm_pending").await?;
        "accepted"
    };
    Ok(Receipt {
        status: status.into(),
        source_id: m.source_id.clone(),
        revision: m.revision,
    })
}

fn validate_lens(lens: &Lens) -> Result<()> {
    if [lens.as_of, lens.known_by]
        .into_iter()
        .flatten()
        .any(|day| !valid_date(day))
    {
        return Err(LabError::Invalid("Use calendar dates from year 1 through 9999.").into());
    }
    Ok(())
}

// The visibility filter precedes projection. Newest known revision wins even if
// processing it is delayed, so a pending edit cannot reveal its obsolete value.
pub(crate) async fn snapshot(
    db: &impl GenericClient,
    project: &str,
    lens: Lens,
) -> Result<Snapshot> {
    snapshots(db, &[project], &lens)
        .await?
        .pop()
        .context("Missing project snapshot")
}

// A lateral subquery keeps revisions, intake gaps and message IDs scoped
// to one project even when several projects reuse the same IDs.
async fn snapshots(
    db: &impl GenericClient,
    projects: &[&str],
    lens: &Lens,
) -> Result<Vec<Snapshot>> {
    validate_lens(lens)?;
    for project in projects {
        valid_id(project)?;
    }
    let coverage = db.query(
        "SELECT intake.*, hidden.*, p.project
         FROM unnest($1::text[]) WITH ORDINALITY p(project, n)
         CROSS JOIN LATERAL (
           SELECT COALESCE(bool_or(
               i.partial AND ($2::date IS NULL OR i.partial_since <= $2)
               OR k.state='missing' AND k.part='prompt' AND ($2::date IS NULL OR k.observed_at::date <= $2)
               OR k.conflict_since IS NOT NULL AND k.state='stored'
                  AND ($2::date IS NULL OR k.conflict_since <= $2)
                  AND EXISTS (SELECT FROM gm.origins o WHERE o.project=i.project AND o.source_id=k.source_id
                                AND o.revoked_at IS NULL AND o.forgotten_at IS NULL)
           ),false) AS awaiting,
           COALESCE(bool_or(i.paused OR (k.state IN ('paused','filtered','missing')
                AND ($2::date IS NULL OR k.observed_at::date <= $2))),false) AS excluded,
           COALESCE(bool_or(i.watched_version IS NOT NULL AND NOT i.paused),false) AS watched
           FROM gm.intake_sessions i LEFT JOIN gm.intake_slots k
             ON k.session_id=i.session_id AND (k.reverted_at IS NULL OR k.reverted_at::date > $2)
           WHERE i.project=p.project
         ) intake
         CROSS JOIN LATERAL (
           SELECT count(*) FILTER (WHERE s.state='pending') AS parked_pending,
                  count(*) FILTER (WHERE s.state='failed') AS parked_failed,
                  count(*) > 0 AS has_hidden
           FROM gm.origins o LEFT JOIN gm.sources s
             ON (s.project,s.source_id)=(o.project,o.source_id) AND o.revoked_at IS NULL
               AND ($2::date IS NULL OR s.learned_on <= $2) AND s.state<>'ready'
           WHERE o.project=p.project AND (o.forgotten_at IS NOT NULL OR o.revoked_at IS NOT NULL)
         ) hidden ORDER BY p.n", &[&projects, &lens.known_by]).await?;
    ensure!(coverage.len() == projects.len(), "Missing project coverage");
    let rows = db
        .query(
            "SELECT e.*,loc.location,slot.identity_known_on,slot.time_known_on,slot.native_position,
                EXISTS(SELECT FROM gm.intake_slots skipped
                       WHERE skipped.session_id=slot.session_id AND skipped.turn_id=slot.turn_id
                         AND skipped.part='prompt' AND skipped.state='filtered'
                         AND ($2::date IS NULL OR skipped.observed_at::date <= $2)) AS incomplete_turn,
                COALESCE((SELECT jsonb_agg(r.location ORDER BY r.observed_on, r.location)
                     FROM gm.locations r WHERE (r.project,r.source_id,r.revision)=(e.project,e.source_id,e.revision)
                     AND ($2::date IS NULL OR r.observed_on <= $2)
                     AND ($3::date IS NULL OR r.observed_on <= $3)), '[]'::jsonb) AS refs
             FROM unnest($1::text[]) p(project) CROSS JOIN LATERAL (
            SELECT DISTINCT ON (s.source_id) s.*,o.speaker,o.role,
                min(s.recorded_at) OVER (PARTITION BY s.source_id) AS first_seen
            FROM gm.sources s JOIN gm.origins o USING (project,source_id)
            WHERE s.project=p.project AND o.revoked_at IS NULL AND o.forgotten_at IS NULL
              AND ($2::date IS NULL OR s.learned_on <= $2)
            ORDER BY s.source_id,s.revision DESC
         ) e JOIN gm.locations loc ON (loc.project,loc.source_id)=(e.project,e.source_id)
            AND loc.revision IS NULL
            LEFT JOIN (gm.intake_slots slot JOIN gm.intake_sessions i USING(session_id))
              ON i.project=e.project AND slot.source_id=e.source_id
              AND slot.session_id IN (loc.location->>'conversation_id', 'fiction-exec-'||(loc.location->>'conversation_id'))
            ORDER BY e.said_on,CASE WHEN slot.time_known_on>$2 THEN NULL
              ELSE (loc.location->>'sent_at')::timestamptz END NULLS LAST,
                     e.first_seen,e.source_id",
            &[&projects, &lens.known_by, &lens.as_of],
        )
        .await?;
    let mut sources: HashMap<&str, Vec<Row>> = projects.iter().map(|&p| (p, Vec::new())).collect();
    for row in rows {
        let project: &str = row.try_get("project")?;
        sources
            .get_mut(project)
            .context("Unexpected evidence group")?
            .push(row);
    }
    // Historical knowledge predates a file change observed on this read.
    let changed = if lens
        .known_by
        .is_none_or(|day| day >= chrono::Utc::now().date_naive())
        && coverage.iter().any(|row| row.get::<_, bool>("watched"))
    {
        crate::intake::changed_groups(db, projects).await?
    } else {
        HashSet::new()
    };
    let mut result = Vec::with_capacity(projects.len());
    for status in coverage {
        let project: &str = status.try_get("project")?;
        let messages = sources.remove(project).context("Missing evidence group")?;
        result.push(
            project_snapshot(
                db,
                project,
                lens.clone(),
                &status,
                messages,
                changed.contains(project),
            )
            .await?,
        );
    }
    ensure!(sources.is_empty(), "Unmatched project evidence");
    Ok(result)
}

async fn project_snapshot(
    db: &impl GenericClient,
    project: &str,
    lens: Lens,
    coverage: &Row,
    rows: Vec<Row>,
    changed: bool,
) -> Result<Snapshot> {
    let awaiting_transcript =
        coverage.try_get::<_, bool>("awaiting")? || (changed && !rows.is_empty());
    let excluded = coverage.try_get::<_, bool>("excluded")?;
    let (mut pending, mut failed) = (0, 0);
    let mut evidence = Vec::new();
    let mut incomplete = HashSet::new();
    for row in rows {
        if row.try_get::<_, bool>("incomplete_turn")? {
            incomplete.insert(row.try_get::<_, String>("source_id")?);
        }
        if row
            .try_get::<_, Option<i32>>("extractor_version")?
            .is_some_and(|v| v != EXTRACTOR)
        {
            pending += 1;
            continue;
        }
        match row.try_get("state")? {
            "pending" => pending += 1,
            "failed" => failed += 1,
            "ready" => evidence.push(Evidence {
                message: read_source(&row)?,
                origin: visible_origin(&row, lens.known_by)?,
                references: row.try_get::<_, Json<Vec<Origin>>>("refs")?.0,
                claims: row.try_get::<_, Json<Vec<Claim>>>("claims")?.0,
            }),
            _ => anyhow::bail!("Unexpected queue state"),
        }
    }
    // A new utterance can change any key. Withhold conclusions until the
    // projection is complete. Readers can still see the processed evidence.
    // A parked message may be a replacement whose effective date the
    // background worker has not derived yet. Reveal no words or identities.
    if !evidence.is_empty() {
        pending += usize::try_from(coverage.try_get::<_, i64>("parked_pending")?)?;
        failed += usize::try_from(coverage.try_get::<_, i64>("parked_failed")?)?;
    }
    let (answers, superseded_keys) =
        if pending + failed == 0 && !awaiting_transcript && !evidence.is_empty() {
            // Only hidden origins and branch ancestry can constrain a
            // decision beyond the permitted evidence in this snapshot.
            let endings = if coverage.try_get::<_, bool>("has_hidden")?
                || crate::graph::has_branch(&evidence)
            {
                crate::graph::endings(db, project, &lens, &evidence).await?
            } else {
                Default::default()
            };
            let (mut current, superseded) = resolve_visible(&evidence, &lens, &endings);
            // A filtered follow-up might have changed what the user meant.
            // Keep the earlier evidence available without presenting this turn
            // as settled or reviving a superseded alternative.
            current.retain(|answer| {
                !answer
                    .citations
                    .iter()
                    .any(|c| incomplete.contains(&c.source_id))
            });
            (current, superseded)
        } else {
            (Vec::new(), Vec::new())
        };
    if let Some(date) = lens.as_of {
        // Retrospective corrections and late announcements can support an
        // earlier claim. Other, unrelated later sources stay out of this view.
        let cited: HashSet<_> = answers
            .iter()
            .flat_map(|a| a.citations.iter())
            .map(|c| (&c.source_id, c.revision))
            .collect();
        evidence.retain(|e| {
            e.message.said_on <= date || cited.contains(&(&e.message.source_id, e.message.revision))
        });
    }
    Ok(Snapshot {
        project: project.into(),
        lens,
        pending,
        failed,
        awaiting_transcript,
        excluded,
        superseded_keys,
        summary: crate::summary::summarize(&answers),
        answers,
        evidence,
    })
}

pub(crate) fn visible_origin(row: &Row, known_by: Option<NaiveDate>) -> Result<Origin> {
    let Json(mut origin): Json<Origin> = row.try_get("location")?;
    // Branch order belongs to the original intake slot only. Keep it out
    // of location JSON, and never use it to order a later identification.
    origin.native_position = row
        .try_get::<_, Option<Json<NativePosition>>>("native_position")?
        .map(|Json(position)| position);
    if let Some(day) = known_by {
        if row
            .try_get::<_, Option<NaiveDate>>("identity_known_on")?
            .is_some_and(|d| d > day)
        {
            origin.message_id = format!("hook-{}", row.try_get::<_, &str>("source_id")?);
            origin.native_position = None;
        }
        if row
            .try_get::<_, Option<NaiveDate>>("time_known_on")?
            .is_some_and(|d| d > day)
        {
            origin.sent_at = None;
            origin.native_position = None;
        }
    }
    Ok(origin)
}
