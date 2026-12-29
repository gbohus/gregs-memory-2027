//! Reconcile one synthetic prompt or reply with an existing turn. We store
//! source text only in the original evidence table, never in a checkpoint.
use super::{Cursor, Event, Part, Session, privacy};
use crate::{
    codex_sample::{ACCOUNT_ID, ASSISTANT_ID, USER_ID},
    model::{Capture, Message, Origin, Role},
    store::{insert_source, valid_id},
};
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Datelike, Utc};
use tokio_postgres::{Transaction, types::Json};
use uuid::Uuid;

impl Part {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Answer => "answer",
        }
    }
}

struct Delivery {
    turn: String,
    part: Part,
    native: Option<String>,
    sent: Option<DateTime<Utc>>,
    text: String,
    observed: DateTime<Utc>,
    from_snapshot: bool,
}

impl Session<'_> {
    /// Exclusions survive replay. A missing slot can be resolved by a later
    /// message. A duplicate notification cannot erase an accepted turn.
    async fn mark(
        &self,
        tx: &Transaction<'_>,
        turn: &str,
        part: Part,
        state: &str,
        at: DateTime<Utc>,
    ) -> Result<()> {
        tx.execute(
            "INSERT INTO gm.intake_slots(session_id,turn_id,part,state,observed_at)
            VALUES($1,$2,$3,$4,$5) ON CONFLICT(session_id,turn_id,part)
            DO UPDATE SET state=EXCLUDED.state WHERE gm.intake_slots.state='missing'",
            &[&self.id, &turn, &part.key(), &state, &at],
        )
        .await?;
        Ok(())
    }

    pub(super) async fn apply_event(
        &self,
        tx: &Transaction<'_>,
        cursor: &Cursor,
        event: Event,
        at: DateTime<Utc>,
        from_snapshot: bool,
    ) -> Result<()> {
        ensure!((1..=9999).contains(&at.year()), "Unsupported receipt date");
        // A stop or interruption can be the first event we receive. Until
        // the prompt is recovered, a previous decision could be stale.
        if let Event::Interrupted { turn }
        | Event::Message {
            turn,
            part: Part::Answer,
            ..
        }
        | Event::Missing {
            turn,
            part: Part::Answer,
        }
        | Event::Excluded {
            turn,
            part: Part::Answer,
        } = &event
        {
            self.mark(
                tx,
                turn,
                Part::Prompt,
                if cursor.paused { "paused" } else { "missing" },
                at,
            )
            .await?;
        }
        let d = match event {
            Event::Ignore => return Ok(()),
            Event::Interrupted { turn } => {
                return self.mark(tx, &turn, Part::Answer, "interrupted", at).await;
            }
            Event::Excluded { turn, part } => {
                return self.exclude(tx, &turn, part, at).await;
            }
            Event::Missing { turn, part } => {
                return self
                    .mark(
                        tx,
                        &turn,
                        part,
                        if cursor.paused { "paused" } else { "missing" },
                        at,
                    )
                    .await;
            }
            Event::Message {
                turn,
                part,
                text,
                native_id,
                sent_at,
            } => Delivery {
                turn,
                part,
                text,
                native: native_id,
                sent: sent_at,
                observed: at,
                from_snapshot,
            },
        };
        let part = d.part;
        let turn = &d.turn;
        let slot = tx
            .query_opt(
                "SELECT state,source_id,native_id FROM gm.intake_slots
            WHERE session_id=$1 AND turn_id=$2 AND part=$3",
                &[&self.id, &turn, &part.key()],
            )
            .await?;
        let stored = if let Some(row) = &slot {
            match row.try_get::<_, &str>(0)? {
                "stored" => true,
                "missing" => false,
                _ => return Ok(()),
            }
        } else {
            false
        };

        if cursor.paused {
            return self.mark(tx, turn, part, "paused", at).await;
        }
        if !stored && let Some(cutoff) = cursor.resume_after {
            // Delayed hooks carry no original timestamp. After a pause they
            // can wake recovery, but cannot establish which side of it they came from.
            match d.sent {
                Some(sent) if sent > cutoff => {}
                Some(_) => return self.mark(tx, turn, part, "paused", at).await,
                None => return self.mark(tx, turn, part, "missing", at).await,
            }
        }
        if !privacy::permitted(&d.text) {
            if from_snapshot {
                return self.exclude(tx, turn, part, at).await;
            }
            if let Some(row) = &slot
                && stored
            {
                return Err(super::Mismatch {
                    source_id: row.try_get(1)?,
                    on: at.date_naive(),
                }
                .into());
            }
            return self.mark(tx, turn, part, "filtered", at).await;
        }
        if let Some(time) = d.sent {
            ensure!(
                time <= at && (1..=9999).contains(&time.year()),
                "Unexpected source date"
            );
        }
        if let Some(id) = &d.native {
            valid_id(id)?;
            ensure!(
                tx.query_opt(
                    "SELECT 1 FROM gm.intake_slots
                WHERE session_id=$1 AND native_id=$2 AND (turn_id<>$3 OR part<>$4)",
                    &[&self.id, id, &turn, &part.key()]
                )
                .await?
                .is_none(),
                "Reused native message identity"
            );
        }
        if part == Part::Answer {
            // A reply to a filtered, paused or absent prompt could reproduce
            // the user's text. Never save an orphan reply as an independent source.
            let prompt = tx
                .query_opt(
                    "SELECT CASE WHEN o.revoked_at IS NOT NULL THEN 'withdrawn' ELSE s.state END,
                        l.location->>'sent_at'
                FROM gm.intake_slots s
                LEFT JOIN gm.origins o ON o.project=$3 AND o.source_id=s.source_id
                LEFT JOIN gm.locations l ON l.project=$3 AND
                l.source_id=s.source_id AND l.revision IS NULL WHERE s.session_id=$1
                AND s.turn_id=$2 AND s.part='prompt'",
                    &[&self.id, &turn, &self.project],
                )
                .await?;
            let permitted = match prompt.as_ref().map(|r| r.get::<_, &str>(0)) {
                Some("stored") => true,
                Some("missing") | None => false,
                _ => return self.mark(tx, turn, part, "filtered", at).await,
            };
            if !permitted {
                return self.mark(tx, turn, part, "missing", at).await;
            }
            if let (Some(time), Some(sent)) =
                (d.sent, prompt.and_then(|r| r.get::<_, Option<String>>(1)))
            {
                ensure!(
                    time >= sent.parse::<DateTime<Utc>>()?,
                    "Reply precedes its prompt"
                );
            }
        }
        if let Some(row) = slot
            && stored
        {
            return self
                .match_existing(tx, &d, row.try_get(1)?, row.try_get(2)?)
                .await;
        }
        self.add(tx, &d).await
    }

    async fn add(&self, tx: &Transaction<'_>, d: &Delivery) -> Result<()> {
        let source = format!("cap-{}", Uuid::new_v4().simple());
        let (speaker, role, actor) = match d.part {
            Part::Prompt => ("Riley", Role::Lead, USER_ID),
            Part::Answer => ("Assistant", Role::Agent, ASSISTANT_ID),
        };
        let mut origin = Origin {
            app: "Codex".into(),
            account_id: Some(ACCOUNT_ID.into()),
            actor_id: Some(actor.into()),
            workspace_id: "fiction-studio".into(),
            workspace: "Fictional studio".into(),
            project_id: None,
            project: None,
            conversation_id: self.id.into(),
            conversation: "Synthetic Codex dialogue".into(),
            turn_id: Some(d.turn.clone()),
            message_id: d.native.clone().unwrap_or_else(|| format!("hook-{source}")),
            sent_at: d.sent,
        };
        if !self.projectless {
            origin.project_id = Some("atlas".into());
            origin.project = Some("Atlas".into());
        }
        let input = Capture {
            request_id: source.clone(),
            origin: Some(origin),
            message: Message {
                project: self.project.into(),
                source_id: source.clone(),
                revision: 1,
                speaker: speaker.into(),
                role,
                text: d.text.clone(),
                said_on: d.sent.unwrap_or(d.observed).date_naive(),
                learned_on: d.observed.date_naive(),
            },
        };
        insert_source(tx, &input).await?;
        tx.execute("INSERT INTO gm.intake_slots(session_id,turn_id,part,state,source_id,native_id,observed_at)
            VALUES($1,$2,$3,'stored',$4,$5,$6) ON CONFLICT(session_id,turn_id,part)
            DO UPDATE SET state='stored',source_id=$4,native_id=$5,observed_at=$6
            WHERE gm.intake_slots.state='missing'",
            &[&self.id,&d.turn,&d.part.key(),&source,&d.native,&d.observed]).await?;
        Ok(())
    }

    async fn match_existing(
        &self,
        tx: &Transaction<'_>,
        d: &Delivery,
        source: &str,
        native: Option<&str>,
    ) -> Result<()> {
        let row=tx.query_opt("SELECT l.location, s.body=$3, s.learned_on, s.said_on FROM gm.sources s
            JOIN gm.origins o USING(project,source_id)
            JOIN gm.locations l ON (l.project,l.source_id)=(s.project,s.source_id) AND l.revision IS NULL
            WHERE s.project=$1 AND s.source_id=$2 AND s.revision=1 AND o.revoked_at IS NULL FOR UPDATE OF o",
            &[&self.project,&source,&d.text]).await?;
        let Some(row) = row else { return Ok(()) };
        let Json(mut origin): Json<Origin> = row.try_get(0)?;
        let learned: chrono::NaiveDate = row.try_get(2)?;
        let stated: chrono::NaiveDate = row.try_get(3)?;
        let day = d.observed.date_naive();
        if !row.try_get::<_, bool>(1)?
            || native.zip(d.native.as_deref()).is_some_and(|(a, b)| a != b)
            || origin.sent_at.zip(d.sent).is_some_and(|(a, b)| a != b)
            || d.sent.is_some_and(|time| time.date_naive() > learned)
        {
            return Err(super::Mismatch {
                source_id: source.to_owned(),
                on: day,
            }
            .into());
        }
        if !d.from_snapshot {
            return Ok(());
        }
        ensure!(
            day >= learned,
            "Transcript observation predates first receipt"
        );
        let identify = native.is_none() && d.native.is_some();
        let dated = origin.sent_at.is_none() && d.sent.is_some();
        if identify && let Some(id) = &d.native {
            origin.message_id.clone_from(id);
        }
        if dated && let Some(sent) = d.sent {
            if sent.date_naive() != stated {
                // A corrected original date can change the meaning of "today".
                // Preserve the receipt-date interpretation for historical readers.
                let (speaker, role) = match d.part {
                    Part::Prompt => ("Riley", Role::Lead),
                    Part::Answer => ("Assistant", Role::Agent),
                };
                insert_source(
                    tx,
                    &Capture {
                        request_id: format!("{source}-date"),
                        origin: None,
                        message: Message {
                            project: self.project.into(),
                            source_id: source.into(),
                            revision: 2,
                            speaker: speaker.into(),
                            role,
                            text: d.text.clone(),
                            said_on: sent.date_naive(),
                            learned_on: day,
                        },
                    },
                )
                .await?;
            }
            origin.sent_at = Some(sent);
        }
        if identify || dated {
            tx.execute("UPDATE gm.locations SET location=$3 WHERE project=$1 AND source_id=$2 AND revision IS NULL",
                &[&self.project,&source,&Json(origin)]).await?;
        }
        tx.execute(
            "UPDATE gm.intake_slots
            SET native_id=COALESCE(native_id,$2),
                identity_known_on=CASE WHEN $3 THEN $5 ELSE identity_known_on END,
                time_known_on=CASE WHEN $4 THEN $5 ELSE time_known_on END,
                conflict_since=NULL WHERE source_id=$1",
            &[&source, &d.native, &identify, &dated, &day],
        )
        .await?;
        Ok(())
    }

    // An original transcript can reveal an attachment or sensitive field
    // that a text-only hook omitted. Remove any provisional copy and, for a
    // prompt, its potentially revealing reply. Retain the exclusion on replay.
    async fn exclude(
        &self,
        tx: &Transaction<'_>,
        turn: &str,
        part: Part,
        at: DateTime<Utc>,
    ) -> Result<()> {
        self.remove_text(tx, turn, part == Part::Prompt, "filtered")
            .await?;
        self.mark(tx, turn, part, "filtered", at).await
    }

    // Forget a simulated turn and its reply. Keep opaque receipt IDs only.
    // No operation here affects Codex originals, exports or prior backups.
    pub(super) async fn forget(&self, tx: &Transaction<'_>, source: &str) -> Result<()> {
        valid_id(source)?;
        let turn: String = tx
            .query_opt(
                "SELECT turn_id FROM gm.intake_slots
            WHERE session_id=$1 AND source_id=$2",
                &[&self.id, &source],
            )
            .await?
            .context("Source unavailable for this session")?
            .try_get(0)?;
        self.remove_text(tx, &turn, true, "forgotten").await
    }

    async fn remove_text(
        &self,
        tx: &Transaction<'_>,
        turn: &str,
        include_prompt: bool,
        state: &str,
    ) -> Result<()> {
        let ids = tx
            .query(
                "SELECT source_id FROM gm.intake_slots
             WHERE session_id=$1 AND turn_id=$2 AND state='stored'
               AND ($3 OR part='answer') FOR UPDATE",
                &[&self.id, &turn, &include_prompt],
            )
            .await?;
        for row in ids {
            let id: &str = row.try_get(0)?;
            tx.execute(
                "UPDATE gm.intake_slots SET state=$2, conflict_since=NULL,
                 source_id=CASE WHEN $2='forgotten' THEN source_id END WHERE source_id=$1",
                &[&id, &state],
            )
            .await?;
            let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&self.project, &id];
            tx.execute(
                "UPDATE gm.origins SET revoked_at=COALESCE(revoked_at,clock_timestamp()),
                speaker='Removed' WHERE project=$1 AND source_id=$2",
                params,
            )
            .await?;
            tx.execute(
                "DELETE FROM gm.requests WHERE project=$1 AND source_id=$2",
                params,
            )
            .await?;
            tx.execute(
                "DELETE FROM gm.locations WHERE project=$1 AND source_id=$2",
                params,
            )
            .await?;
            tx.execute(
                "DELETE FROM gm.sources WHERE project=$1 AND source_id=$2",
                params,
            )
            .await?;
        }
        Ok(())
    }
}
