//! Reconcile one synthetic prompt or reply with an existing turn. We store
//! source text only in the original evidence table, never in a checkpoint.
use super::{Cursor, Event, FixtureProject, Part, Session, privacy};
use crate::{
    codex_sample::{ACCOUNT_ID, ASSISTANT_ID, USER_ID},
    model::{Capture, Message, Origin, Role},
    store::{insert_source, valid_id},
};
use anyhow::{Result, ensure};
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
    native_revision: Option<String>,
    position: Option<crate::model::NativePosition>,
    sent: Option<DateTime<Utc>>,
    text: String,
    observed: DateTime<Utc>,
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
            VALUES($1,$2,$3,$4,$5) ON CONFLICT(session_id,turn_id,part,prompt_key)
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
            Event::ExcludedPrompt { turn, native_id } => {
                return self
                    .exclude(tx, &turn, Part::Prompt, Some(&native_id), at)
                    .await;
            }
            Event::Excluded { turn, part } => {
                return self.exclude(tx, &turn, part, None, at).await;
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
                native_revision,
                ordinal,
                sent_at,
            } => Delivery {
                turn,
                part,
                text,
                native: native_id,
                native_revision,
                position: ordinal.map(|ordinal| crate::model::NativePosition {
                    ordinal,
                    end_byte_offset: cursor.offset as u64,
                    generation: cursor.generation,
                    inherited: cursor.inherited,
                    fork: cursor.fork,
                }),
                sent: sent_at,
                observed: at,
            },
        };
        let part = d.part;
        let turn = &d.turn;
        // Only an individually verified native prompt can be a second
        // input. Signals without a revision still address the original slot.
        let candidate = match (part, &d.native_revision, d.native.as_deref()) {
            (Part::Prompt, Some(_), Some(id)) => id,
            _ => "",
        };
        if !privacy::permitted(&d.text) {
            let verified = (!candidate.is_empty()).then_some(candidate);
            return self.exclude(tx, turn, part, verified, at).await;
        }
        let mut slot = tx
            .query_opt(
                "SELECT state,source_id,native_id FROM gm.intake_slots
            WHERE session_id=$1 AND turn_id=$2 AND part=$3 AND prompt_key IN ('',$4)
            ORDER BY (prompt_key='') LIMIT 1",
                &[&self.id, &turn, &part.key(), &candidate],
            )
            .await?;
        let mut prompt_key = "";
        let mut dormant = false;
        if !candidate.is_empty()
            && let Some(row) = &slot
            && let Some(first) = row.try_get::<_, Option<&str>>(2)?
            && first != candidate
        {
            // Follow-ups during forgetting inherit the turn's visibility.
            // Otherwise restoring the turn could endorse a stale choice.
            match row.try_get::<_, &str>(0)? {
                "stored" => {}
                "forgotten" => dormant = true,
                _ => return Ok(()),
            }
            prompt_key = candidate;
            slot = None;
        }
        let stored = if let Some(row) = &slot {
            match row.try_get::<_, &str>(0)? {
                "stored" | "forgotten" => true,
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
            // Undated records cannot establish which side of a pause they came from.
            match d.sent {
                Some(sent) if sent > cutoff => {}
                Some(_) => return self.mark(tx, turn, part, "paused", at).await,
                None => return self.mark(tx, turn, part, "missing", at).await,
            }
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
            let prompts = tx
                .query(
                    "SELECT CASE WHEN o.revoked_at IS NOT NULL
                        THEN 'withdrawn' ELSE s.state END,
                        l.location->>'sent_at'
                FROM gm.intake_slots s
                LEFT JOIN gm.origins o ON o.project=$3 AND o.source_id=s.source_id
                LEFT JOIN gm.locations l ON l.project=$3 AND
                l.source_id=s.source_id AND l.revision IS NULL WHERE s.session_id=$1
                AND s.turn_id=$2 AND s.part='prompt'",
                    &[&self.id, &turn, &self.project],
                )
                .await?;
            if prompts.is_empty() {
                return self.mark(tx, turn, part, "missing", at).await;
            }
            for prompt in prompts {
                match prompt.try_get::<_, &str>(0)? {
                    "stored" => {}
                    // Only allow rechecking an already parked reply.
                    "forgotten" if stored => {}
                    "missing" => return self.mark(tx, turn, part, "missing", at).await,
                    _ => return self.mark(tx, turn, part, "filtered", at).await,
                }
                if let (Some(time), Some(sent)) = (d.sent, prompt.try_get::<_, Option<&str>>(1)?) {
                    ensure!(
                        time >= sent.parse::<DateTime<Utc>>()?,
                        "Reply precedes its prompt"
                    );
                }
            }
        }
        if let Some(row) = slot
            && stored
        {
            return self
                .match_existing(tx, &d, row.try_get(1)?, row.try_get(2)?)
                .await;
        }
        let source = self
            .add(tx, &d, &cursor.conversation_id, cursor.project, prompt_key)
            .await?;
        if dormant {
            crate::retention::set_forgotten(tx, self.project, &source, true).await?;
        }
        Ok(())
    }

    async fn add(
        &self,
        tx: &Transaction<'_>,
        d: &Delivery,
        conversation_id: &str,
        project: Option<FixtureProject>,
        prompt_key: &str,
    ) -> Result<String> {
        let source = format!("cap-{}", Uuid::new_v4().simple());
        let (speaker, role, actor) = match d.part {
            Part::Prompt => ("Riley", Role::Lead, USER_ID),
            Part::Answer => ("Assistant", Role::Agent, ASSISTANT_ID),
        };
        let origin = Origin {
            app: "Codex".into(),
            account_id: Some(ACCOUNT_ID.into()),
            actor_id: Some(actor.into()),
            workspace_id: "fiction-studio".into(),
            workspace: "Fictional studio".into(),
            project_id: project.map(|p| p.id.to_owned()),
            project: project.map(|p| p.name.to_owned()),
            conversation_id: conversation_id.into(),
            conversation: "Synthetic Codex dialogue".into(),
            turn_id: Some(d.turn.clone()),
            message_id: d.native.clone().unwrap_or_else(|| format!("hook-{source}")),
            native_revision: d.native_revision.clone(),
            sent_at: d.sent,
            native_position: None,
        };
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
        tx.execute("INSERT INTO gm.intake_slots(session_id,turn_id,part,state,source_id,native_id,observed_at,prompt_key,native_position)
            VALUES($1,$2,$3,'stored',$4,$5,$6,$7,$8) ON CONFLICT(session_id,turn_id,part,prompt_key)
            DO UPDATE SET state='stored',source_id=$4,native_id=$5,observed_at=$6,native_position=$8
            WHERE gm.intake_slots.state='missing'",
            &[&self.id,&d.turn,&d.part.key(),&source,&d.native,&d.observed,&prompt_key,&d.position.map(Json)]).await?;
        Ok(source)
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
            WHERE s.project=$1 AND s.source_id=$2 AND s.revision=1
              AND o.revoked_at IS NULL FOR UPDATE OF o",
            &[&self.project,&source,&d.text]).await?;
        let Some(row) = row else { return Ok(()) };
        let Json(mut origin): Json<Origin> = row.try_get(0)?;
        let learned: chrono::NaiveDate = row.try_get(2)?;
        let stated: chrono::NaiveDate = row.try_get(3)?;
        let day = d.observed.date_naive();
        if !row.try_get::<_, bool>(1)?
            || origin.native_revision != d.native_revision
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
                crate::store::correct_intake_date(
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

    // A legacy hook could omit an attachment or sensitive passage. Hide the
    // entire affected source, including replies to an excluded prompt, even
    // if forgotten. Preserve the original content, identity and receipts.
    async fn exclude(
        &self,
        tx: &Transaction<'_>,
        turn: &str,
        part: Part,
        native_prompt: Option<&str>,
        at: DateTime<Utc>,
    ) -> Result<()> {
        if let Some(id) = native_prompt {
            // Record a separate, text-free exclusion when a different input
            // was already admitted on this turn. A replay reuses the marker.
            tx.execute(
                "INSERT INTO gm.intake_slots(session_id,turn_id,part,state,
                    native_id,prompt_key,observed_at)
                 SELECT $1,$2,'prompt','filtered',$3,$3,$4 WHERE EXISTS (
                   SELECT FROM gm.intake_slots WHERE session_id=$1 AND turn_id=$2
                     AND part='prompt' AND prompt_key='' AND native_id<>$3)
                 ON CONFLICT (session_id,turn_id,part,prompt_key) DO NOTHING",
                &[&self.id, &turn, &id, &at],
            )
            .await?;
        }
        let changed = tx
            .execute(
                "WITH affected AS (
                UPDATE gm.intake_slots SET state='filtered',conflict_since=NULL
                 WHERE session_id=$1 AND turn_id=$2 AND state IN ('stored','forgotten','missing')
                   AND (part='answer' OR ($3 AND
                        ($4::text IS NULL OR native_id IS NULL OR native_id=$4)))
                 RETURNING source_id
             )
             UPDATE gm.origins o SET revoked_at=clock_timestamp() FROM affected
             WHERE o.project=$5 AND o.source_id=affected.source_id AND o.revoked_at IS NULL",
                &[
                    &self.id,
                    &turn,
                    &(part == Part::Prompt),
                    &native_prompt,
                    &self.project,
                ],
            )
            .await?;
        if changed > 0 {
            crate::graph::refresh(tx, self.project).await?;
        }
        self.mark(tx, turn, part, "filtered", at).await
    }

    pub(super) async fn forget(&self, tx: &Transaction<'_>, source: &str) -> Result<()> {
        valid_id(source)?;
        ensure!(
            tx.query_opt(
                "SELECT 1 FROM gm.intake_slots
                 WHERE session_id=$1 AND source_id=$2 AND state IN ('stored','forgotten')",
                &[&self.id, &source],
            )
            .await?
            .is_some(),
            "Source unavailable for this session"
        );
        crate::retention::set_forgotten(tx, self.project, source, true).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{intake::Action, model::Lens, store::Store};
    use serde_json::json;

    #[tokio::test]
    #[ignore = "requires scripts/lab test"]
    async fn a_late_exclusion_revokes_both_legacy_sources_without_losing_lineage() -> Result<()> {
        ensure!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
        let db = Store::connect().await?;
        db.init().await?;
        let mut client = db.client().await?;
        let at: DateTime<Utc> = "2027-01-05T12:00:00Z".parse()?;
        for forgotten in [false, true] {
            let id = format!("fiction-legacy-{forgotten}");
            let project = format!("sim-legacy-{forgotten}");
            let session = Session {
                id: &id,
                project: &project,
                projectless: false,
            };
            // Reproduce a pre-upgrade pair with no native ID or original time.
            let tx = client.transaction().await?;
            tx.execute(
                "INSERT INTO gm.intake_sessions(session_id,project,projectless,hook_mode)
                 VALUES($1,$2,false,'hook')",
                &[&id, &project],
            )
            .await?;
            for (part, text) in [
                (Part::Prompt, "I chose BirchDB."),
                (Part::Answer, "BirchDB confirmed."),
            ] {
                session
                    .add(
                        &tx,
                        &Delivery {
                            turn: "turn-1".into(),
                            part,
                            native: None,
                            native_revision: None,
                            position: None,
                            sent: None,
                            text: text.into(),
                            observed: at,
                        },
                        &id,
                        Some(crate::intake::ATLAS),
                        "",
                    )
                    .await?;
            }
            tx.commit().await?;
            db.drain().await?;
            let evidence = db.recall(&project, Lens::default()).await?.evidence;
            assert_eq!(evidence.len(), 2);
            if forgotten {
                session
                    .apply(&db, Action::Forget(&evidence[0].message.source_id))
                    .await?;
            }
            let signal = json!({"hook_event_name":"UserPromptSubmit","session_id":id,
                "cwd":"/demo/Atlas","turn_id":"turn-1","prompt":"Different words."})
            .to_string();
            let upgraded = session
                .apply(&db, Action::Signal(signal.as_bytes(), at))
                .await?;
            assert_eq!(upgraded.hook_mode.as_deref(), Some("signal"));
            assert_eq!(upgraded.conflicts, 0);
            let header = json!({"type":"session_meta","payload":{"id":id,"thread_source":"user",
                "cwd":"/demo/Atlas","originator":"Codex Desktop"}});
            let mixed = json!({"type":"response_item","payload":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":"I chose BirchDB."},{"type":"input_image"}],
                "internal_chat_message_metadata_passthrough":{"turn_id":"turn-1","content_item_kinds":["text","image"]}}});
            let original = format!("{header}\n{mixed}\n");
            for action in [
                Action::Follow(original.as_bytes(), at),
                Action::Hook(signal.as_bytes(), at),
            ] {
                let status = session.apply(&db, action).await?;
                assert_eq!(
                    (status.stored, status.forgotten, status.filtered),
                    (0, 0, 2)
                );
            }
            assert!(
                db.recall(&project, Lens::default())
                    .await?
                    .evidence
                    .is_empty()
            );
            for item in evidence {
                let source = &item.message.source_id;
                assert!(db.restore(&project, source).await.is_err());
                client.query_one(
                    "SELECT 1 FROM gm.sources s JOIN gm.requests r USING(project,source_id,revision)
                     JOIN gm.origins o USING(project,source_id)
                     JOIN gm.locations l ON l.project=s.project AND l.source_id=s.source_id
                     JOIN gm.intake_slots k ON k.source_id=s.source_id
                     WHERE s.project=$1 AND s.source_id=$2 AND s.body=$3 AND k.state='filtered'
                       AND o.revoked_at IS NOT NULL AND l.location->>'message_id'=$4",
                    &[&project,source,&item.message.text,&item.origin.message_id]
                ).await?;
            }
        }
        Ok(())
    }
}
