//! One local operator, project-scoped sources and a durable background queue.
//! A committed receipt guarantees storage. Claims become available separately.
use crate::{extract::extract, model::*, resolve::resolve};
use anyhow::{Context, Result, ensure};
use chrono::{Datelike, NaiveDate};
use serde::Serialize;
use std::{
    collections::HashSet, env, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc,
    time::Duration,
};
use tokio::sync::{Notify, Semaphore};
use tokio_postgres::{Client, Config, GenericClient, NoTls, Row, Transaction, types::Json};

const SCHEMA: &str = include_str!("../sql/001_lab.sql");
const EXTRACTOR: i32 = 3;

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

fn read_source(row: &Row) -> Result<Message> {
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
        let (client, connection) = self.config.connect(NoTls).await?;
        tokio::spawn(async move {
            let _permit = permit;
            if connection.await.is_err() {
                eprintln!("PostgreSQL connection closed unexpectedly.");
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
        // Rebuild from the original messages when interpretation changes. Never
        // expose a result from an earlier parser while a repair is pending.
        tx.execute(
            "UPDATE gm.sources s SET state='pending',claims=NULL,processed_at=NULL,extractor_version=NULL
             FROM gm.origins o WHERE s.project=o.project AND s.source_id=o.source_id
               AND o.revoked_at IS NULL AND s.extractor_version < $1", &[&EXTRACTOR]).await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn projects(&self) -> Result<Vec<String>> {
        let db = self.client().await?;
        let rows = db
            .query(
                "SELECT DISTINCT project FROM gm.origins ORDER BY project",
                &[],
            )
            .await?;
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
        for input in inputs {
            validate(input)?;
        }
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
        let db = self.client().await?;
        // A visibility change. Keep the tombstone so retries cannot restore a source.
        Ok(db
            .execute(
                "UPDATE gm.origins SET revoked_at = COALESCE(revoked_at,clock_timestamp())
             WHERE project=$1 AND source_id=$2",
                &[&project, &source],
            )
            .await?
            > 0)
    }

    pub async fn process_one(&self) -> Result<bool> {
        let mut db = self.client().await?;
        let tx = db.transaction().await?;
        // The row lock is also the work lease. A crash rolls back the result and
        // releases the lock. Other workers can claim other rows in the meantime.
        let row = tx.query_opt(
            "SELECT s.*,o.speaker,o.role FROM gm.sources s JOIN gm.origins o USING(project,source_id)
             WHERE s.state='pending' AND o.revoked_at IS NULL
             ORDER BY s.recorded_at,s.project,s.source_id,s.revision LIMIT 1
             FOR UPDATE OF s SKIP LOCKED", &[]).await?;
        let Some(row) = row else { return Ok(false) };
        let m = read_source(&row)?;
        let message = m.clone();
        let result = tokio::task::spawn_blocking(move || extract(&message)).await;
        let state = if result.is_ok() { "ready" } else { "failed" };
        let claims = result.ok().map(Json);
        tx.execute(
            "UPDATE gm.sources SET state=$4,claims=$5,processed_at=clock_timestamp(),extractor_version=$6
             WHERE project=$1 AND source_id=$2 AND revision=$3",
            &[&m.project,&m.source_id,&m.revision,&state,&claims,&EXTRACTOR]).await?;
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
        loop {
            match self.process_one().await {
                Ok(true) => continue,
                Err(_) => eprintln!("Worker unavailable. Pending evidence will be retried."),
                Ok(false) => {}
            }
            // In-process writes wake us immediately. Poll for external writes too.
            let _ = tokio::time::timeout(Duration::from_secs(3), self.wake.notified()).await;
        }
    }

    pub async fn recall(&self, project: &str, lens: Lens) -> Result<Snapshot> {
        let db = self.client().await?;
        snapshot(&db, project, lens).await
    }
}

async fn insert_source(tx: &Transaction<'_>, input: &Capture) -> Result<Receipt> {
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
            "SELECT revoked_at IS NULL, speaker=$3 AND role=$4
         FROM gm.origins WHERE project=$1 AND source_id=$2 FOR UPDATE",
            &[&m.project, &m.source_id, &m.speaker, &role],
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
        "accepted"
    };
    Ok(Receipt {
        status: status.into(),
        source_id: m.source_id.clone(),
        revision: m.revision,
    })
}

// The visibility filter precedes projection. Newest known revision wins even if
// processing it is delayed, so a pending edit cannot reveal its obsolete value.
pub(crate) async fn snapshot(
    db: &impl GenericClient,
    project: &str,
    lens: Lens,
) -> Result<Snapshot> {
    valid_id(project)?;
    if [lens.as_of, lens.known_by]
        .into_iter()
        .flatten()
        .any(|day| !valid_date(day))
    {
        return Err(LabError::Invalid("Use calendar dates from year 1 through 9999.").into());
    }
    let rows = db
        .query(
            "SELECT e.*,loc.location,
                COALESCE((SELECT jsonb_agg(r.location ORDER BY r.observed_on, r.location)
                     FROM gm.locations r WHERE (r.project,r.source_id,r.revision)=(e.project,e.source_id,e.revision)
                     AND ($2::date IS NULL OR r.observed_on <= $2)
                     AND ($3::date IS NULL OR r.observed_on <= $3)), '[]'::jsonb) AS refs
             FROM (
            SELECT DISTINCT ON (s.source_id) s.*,o.speaker,o.role,
                min(s.recorded_at) OVER (PARTITION BY s.source_id) AS first_seen
            FROM gm.sources s JOIN gm.origins o USING (project,source_id)
            WHERE s.project=$1 AND o.revoked_at IS NULL
              AND ($2::date IS NULL OR s.learned_on <= $2)
            ORDER BY s.source_id,s.revision DESC
         ) e JOIN gm.locations loc ON (loc.project,loc.source_id)=(e.project,e.source_id)
            AND loc.revision IS NULL
            ORDER BY e.said_on,(loc.location->>'sent_at')::timestamptz NULLS LAST,
                     e.first_seen,e.source_id",
            &[&project, &lens.known_by, &lens.as_of],
        )
        .await?;
    let (mut pending, mut failed) = (0, 0);
    let mut evidence = Vec::new();
    for row in rows {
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
                origin: row.try_get::<_, Json<Origin>>("location")?.0,
                references: row.try_get::<_, Json<Vec<Origin>>>("refs")?.0,
                claims: row.try_get::<_, Json<Vec<Claim>>>("claims")?.0,
            }),
            _ => anyhow::bail!("Unexpected queue state"),
        }
    }
    // A new utterance can change any key. Withhold conclusions until the
    // projection is complete. Readers can still see the processed evidence.
    let answers = if pending + failed == 0 {
        resolve(&evidence, &lens)
    } else {
        Vec::new()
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
        summary: crate::summary::summarize(&answers),
        answers,
        evidence,
    })
}
