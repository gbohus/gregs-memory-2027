//! Forgetting is reversible. It never rewrites the original or grants access.
//! Changes to an admitted turn cover its prompt and reply together.
use crate::store::{LabError, Store, valid_id};
use anyhow::Result;
use tokio_postgres::Transaction;

impl Store {
    pub async fn forget(&self, project: &str, source: &str) -> Result<bool> {
        self.set_dormant(project, source, true).await
    }
    pub async fn restore(&self, project: &str, source: &str) -> Result<bool> {
        self.set_dormant(project, source, false).await
    }
    async fn set_dormant(&self, project: &str, source: &str, dormant: bool) -> Result<bool> {
        valid_id(project)?;
        valid_id(source)?;
        let mut db = self.client().await?;
        let tx = db.transaction().await?;
        let changed = set_forgotten(&tx, project, source, dormant).await?;
        tx.commit().await?;
        Ok(changed)
    }
}

pub(crate) async fn set_forgotten(
    tx: &Transaction<'_>,
    project: &str,
    source: &str,
    dormant: bool,
) -> Result<bool> {
    // Use the same session lock as intake and withdrawal so a delayed
    // reply cannot race the decision to park its prompt.
    let turn = tx
        .query_opt(
            "SELECT i.session_id,k.turn_id FROM gm.intake_sessions i
         JOIN gm.intake_slots k USING(session_id)
         WHERE i.project=$1 AND k.source_id=$2 FOR UPDATE OF i",
            &[&project, &source],
        )
        .await?;
    let mut ids = vec![source.to_owned()];
    if let Some(ref row) = turn {
        // Re-read after taking the session lock. A concurrent edit could
        // have discarded this turn while restore was waiting on that lock.
        ids = tx
            .query(
                "SELECT source_id FROM gm.intake_slots
             WHERE session_id=$1 AND turn_id=$2 AND state IN ('stored','forgotten')
             AND ($3 OR reverted_at IS NULL) ORDER BY source_id FOR UPDATE",
                &[
                    &row.try_get::<_, &str>(0)?,
                    &row.try_get::<_, &str>(1)?,
                    &dormant,
                ],
            )
            .await?
            .into_iter()
            .map(|r| r.get(0))
            .collect();
    }
    let available = tx
        .query(
            "SELECT source_id FROM gm.origins
         WHERE project=$1 AND source_id=ANY($2) AND revoked_at IS NULL
         ORDER BY source_id FOR UPDATE",
            &[&project, &ids],
        )
        .await?
        .into_iter()
        .map(|r| r.get::<_, String>(0))
        .collect::<Vec<_>>();
    if !available.iter().any(|id| id == source) {
        return Err(LabError::Unavailable.into());
    }
    let changed = tx
        .execute(
            "UPDATE gm.origins SET forgotten_at=CASE WHEN $3 THEN statement_timestamp() END
         WHERE project=$1 AND source_id=ANY($2) AND revoked_at IS NULL
           AND (forgotten_at IS NOT NULL) <> $3",
            &[&project, &available, &dormant],
        )
        .await?;
    if let Some(row) = turn {
        tx.execute(
            "UPDATE gm.intake_slots SET state=CASE WHEN $3 THEN 'forgotten' ELSE 'stored' END
             WHERE session_id=$1 AND source_id=ANY($2) AND state IN ('stored','forgotten')",
            &[&row.try_get::<_, &str>(0)?, &available, &dormant],
        )
        .await?;
    }
    if changed > 0 && !dormant {
        tx.batch_execute("NOTIFY gm_pending").await?;
    }
    Ok(changed > 0)
}
