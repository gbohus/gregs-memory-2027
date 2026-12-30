//! Native edits keep the conversation ID but change physical files. Park
//! only previously admitted turns absent from the verified retained prefix.
use super::{Cursor, Event, Part, Session};
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use std::collections::HashSet;
use tokio_postgres::Transaction;

#[derive(Default)]
pub(super) struct Edit {
    pub(super) digest: Option<Vec<u8>>,
    pub(super) pending: Option<String>,
    // While checking a parent, each ordinal must end at the exact declared
    // byte boundary. The active file may instead have an incomplete tail.
    pub(super) ordinal: Option<u64>,
    retained: HashSet<String>,
    first_prompt: Option<Option<String>>,
}

impl Edit {
    pub(super) fn new(digest: Option<Vec<u8>>, pending: Option<String>) -> Self {
        Self {
            digest,
            pending,
            ..Self::default()
        }
    }

    pub(super) fn observe(&mut self, event: &Event) {
        if self.ordinal.is_some() {
            let turn = match event {
                Event::Message { turn, .. }
                | Event::ExcludedPrompt { turn, .. }
                | Event::Excluded { turn, .. }
                | Event::Interrupted { turn }
                | Event::Missing { turn, .. } => turn,
                Event::Ignore => return,
            };
            self.retained.insert(turn.clone());
        } else if self.pending.is_some() && self.first_prompt.is_none() {
            // A filtered first prompt consumes the pairing opportunity.
            // Never link a later unrelated decision in its place.
            self.first_prompt = match event {
                Event::Message {
                    part: Part::Prompt,
                    native_id,
                    ..
                } => Some(native_id.clone()),
                Event::Ignore => None,
                _ => Some(None),
            };
        }
    }
}

impl Cursor {
    pub(super) fn rewind(&mut self) {
        self.offset = 0;
        self.digest = None;
        self.partial = false;
        self.active_turn = None;
        self.edit.ordinal = None;
    }
}

impl Session<'_> {
    pub(super) async fn park_cut(
        &self,
        tx: &Transaction<'_>,
        edit: &mut Edit,
        at: DateTime<Utc>,
    ) -> Result<()> {
        // Intake, withdrawal and restore all lock the same session row.
        // Keep the original rows, access settings and idempotency receipts.
        let surviving = edit.retained.drain().collect::<Vec<_>>();
        let rows = tx
            .query(
                "WITH discarded AS (
                UPDATE gm.intake_slots SET reverted_at=$3,
                   state=CASE WHEN state='stored' THEN 'forgotten' ELSE state END
                WHERE session_id=$1 AND NOT(turn_id=ANY($2)) AND reverted_at IS NULL
                RETURNING part,source_id,native_position,prompt_key
             ), parked AS (
                UPDATE gm.origins SET forgotten_at=COALESCE(forgotten_at,$3)
                WHERE project=$4 AND revoked_at IS NULL
                  AND source_id IN (SELECT source_id FROM discarded)
             )
             SELECT source_id,prompt_key,native_position->'ordinal' IS NOT NULL
             FROM discarded WHERE part='prompt'
             ORDER BY native_position->'ordinal' NULLS FIRST",
                &[&self.id, &surviving, &at, &self.project],
            )
            .await?;
        // A gap or unknown order makes pairing unsafe. The edit still
        // retires those turns and the replacement can speak for itself.
        edit.pending = match rows.first() {
            Some(row) if row.try_get::<_, &str>(1)?.is_empty() && row.try_get::<_, bool>(2)? => {
                row.try_get(0)?
            }
            _ => None,
        };
        Ok(())
    }

    pub(super) async fn finish_edit(
        &self,
        tx: &Transaction<'_>,
        edit: &mut Edit,
        switching: bool,
    ) -> Result<()> {
        let mut refresh = switching;
        if let Some(first) = edit.first_prompt.take()
            && let Some(source) = edit.pending.take()
            && let Some(message) = first
        {
            let paired = tx
                .execute(
                    "UPDATE gm.intake_slots earlier SET replaced_by=later.source_id
                 FROM gm.intake_slots later WHERE earlier.session_id=$1
                   AND earlier.source_id=$2 AND earlier.reverted_at IS NOT NULL
                   AND earlier.replaced_by IS NULL AND earlier.part='prompt'
                   AND later.session_id=$1 AND later.native_id=$3 AND later.part='prompt'
                   AND later.prompt_key='' AND later.state='stored' AND later.reverted_at IS NULL",
                    &[&self.id, &source, &message],
                )
                .await?;
            ensure!(paired <= 1, "Ambiguous native replacement");
            refresh |= paired == 1;
        }
        if refresh {
            crate::graph::refresh(tx, self.project).await?;
        }
        Ok(())
    }
}
