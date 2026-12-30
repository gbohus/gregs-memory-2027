//! Source addresses are metadata. Only an original produces claims.
//! A copy is linked explicitly, never inferred from a matching string.
use crate::{
    model::{Capture, Origin},
    store::{LabError, valid_id},
};
use anyhow::Result;
use chrono::NaiveDate;
use tokio_postgres::{Transaction, types::Json};

fn validate(origin: &Origin) -> Result<()> {
    for id in [
        &origin.workspace_id,
        &origin.conversation_id,
        &origin.message_id,
    ]
    .into_iter()
    .chain(origin.account_id.iter())
    .chain(origin.actor_id.iter())
    .chain(origin.native_revision.iter())
    .chain(origin.project_id.iter())
    .chain(origin.turn_id.iter())
    {
        valid_id(id)?;
    }
    if origin.project_id.is_some() != origin.project.is_some() {
        return Err(LabError::Invalid("Supply both project fields or neither.").into());
    }
    for name in [&origin.app, &origin.workspace, &origin.conversation]
        .into_iter()
        .chain(origin.project.iter())
    {
        if name.trim().is_empty()
            || name.trim() != name
            || name.len() > 240
            || name.chars().any(char::is_control)
        {
            return Err(LabError::Invalid(
                "Use source names of 1 to 240 bytes without control characters.",
            )
            .into());
        }
    }
    Ok(())
}

pub(crate) async fn bind(tx: &Transaction<'_>, input: &Capture) -> Result<()> {
    let m = &input.message;
    // The caller holds the origin lock. Revisions can omit the location but
    // cannot silently attribute an existing message to a different origin.
    if let Some(row)=tx.query_opt(
        "SELECT location FROM gm.locations WHERE project=$1 AND source_id=$2 AND revision IS NULL",
        &[&m.project,&m.source_id]).await? {
        let Json(existing):Json<Origin>=row.try_get(0)?;
        if input.origin.as_ref().is_some_and(|new| *new!=existing) {
            return Err(LabError::Conflict("This source already has a different origin.").into());
        }
        return Ok(());
    }
    let local = Origin::local(&m.project, &m.source_id);
    let address = input.origin.as_ref().unwrap_or(&local);
    validate(address)?;
    if tx.execute(
        "INSERT INTO gm.locations(project,source_id,location) VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
        &[&m.project,&m.source_id,&Json(address)]).await? != 1 {
        return Err(LabError::Conflict("This native message already belongs to another source.").into());
    }
    Ok(())
}

/// Attach a known quote to a revision. This doesn't create a second claim.
/// The fictional operator supplies the link, never the untrusted message text.
pub(crate) async fn reference(
    tx: &Transaction<'_>,
    input: &Capture,
    other: &Origin,
    observed_on: NaiveDate,
) -> Result<()> {
    let m = &input.message;
    validate(other)?;
    if observed_on < m.learned_on {
        return Err(
            LabError::Invalid("The reference must follow the original in this exercise.").into(),
        );
    }
    if tx
        .execute(
            "INSERT INTO gm.locations(project,source_id,revision,location,observed_on)
         VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
            &[
                &m.project,
                &m.source_id,
                &m.revision,
                &Json(other),
                &observed_on,
            ],
        )
        .await?
        == 0
        && tx
            .query_opt(
                "SELECT 1 FROM gm.locations WHERE project=$1 AND source_id=$2
            AND revision=$3 AND location=$4 AND observed_on=$5",
                &[
                    &m.project,
                    &m.source_id,
                    &m.revision,
                    &Json(other),
                    &observed_on,
                ],
            )
            .await?
            .is_none()
    {
        return Err(
            LabError::Conflict("This reference already identifies another message.").into(),
        );
    }
    Ok(())
}
