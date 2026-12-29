//! Re-evaluate a fictional task against today's permitted evidence. A step
//! receipt records a fact inside the lab, never permission for an external action.
use crate::{
    model::{Answer, Lens, Snapshot, SourceRef, Status},
    store::{LabError, Store, snapshot, valid_id},
};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use tokio_postgres::{IsolationLevel, Transaction, types::Json};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Basis {
    Confirmed(BTreeSet<SourceRef>),
    // A negative lookup has a scope, an observation time and a coverage set.
    NoRecordedBlocker(BTreeSet<SourceRef>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Review {
    Unchanged,
    Changed,
    Disputed,
    Unavailable,
    Processing,
    Blocked,
    Incomplete,
}

#[derive(Debug, Serialize)]
pub struct Handoff {
    pub project: String,
    pub task_id: String,
    pub planned_at: DateTime<Utc>,
    pub completed: Vec<String>,
    pub remaining: Vec<String>,
    pub review: BTreeMap<String, Review>,
    pub next_step: Option<String>,
    pub current: Vec<Answer>,
}

fn support(answer: &Answer) -> BTreeSet<SourceRef> {
    answer
        .citations
        .iter()
        .map(|c| SourceRef {
            source_id: c.source_id.clone(),
            revision: c.revision,
        })
        .collect()
}

fn coverage(s: &Snapshot) -> BTreeSet<SourceRef> {
    s.evidence
        .iter()
        .map(|e| SourceRef {
            source_id: e.message.source_id.clone(),
            revision: e.message.revision,
        })
        .collect()
}

// A restricted project cannot prove a negative. Never return details about
// a hidden row, even when the restriction came after the original check.
async fn full_coverage(tx: &Transaction<'_>, project: &str) -> Result<bool> {
    Ok(tx.query_one(
        "SELECT NOT EXISTS (SELECT FROM gm.origins WHERE project=$1 AND revoked_at IS NOT NULL)",
        &[&project]).await?.try_get(0)?)
}

fn check(key: &str, basis: &Basis, s: &Snapshot, full: bool) -> Review {
    if s.failed > 0 {
        return Review::Incomplete;
    }
    if s.pending > 0 {
        return Review::Processing;
    }
    let answer = s.answers.iter().find(|a| a.key == key);
    match basis {
        Basis::Confirmed(before) => match answer {
            Some(a) if a.status == Status::Conflict => Review::Disputed,
            Some(a) if a.status == Status::Confirmed => {
                if support(a) == *before {
                    Review::Unchanged
                } else {
                    Review::Changed
                }
            }
            _ => Review::Unavailable,
        },
        Basis::NoRecordedBlocker(before) => {
            if answer.is_some() {
                Review::Blocked
            } else if !full
                || !before.is_subset(&coverage(s))
                || s.evidence.iter().any(|e| e.claims.is_empty())
            {
                Review::Incomplete
            } else {
                Review::Unchanged
            }
        }
    }
}

impl Store {
    /// Record the scope and source versions behind an ordered list of fictional steps.
    pub async fn plan(
        &self,
        project: &str,
        task: &str,
        keys: &[String],
        steps: &[String],
    ) -> Result<Handoff> {
        valid_id(project)?;
        valid_id(task)?;
        for token in keys.iter().chain(steps) {
            valid_id(token)?;
        }
        if keys.is_empty()
            || keys.len() > 32
            || steps.is_empty()
            || steps.len() > 64
            || steps.iter().collect::<BTreeSet<_>>().len() != steps.len()
            || keys.iter().collect::<BTreeSet<_>>().len() != keys.len()
        {
            return Err(LabError::Invalid(
                "Choose 1 to 32 distinct dependencies and 1 to 64 distinct steps.",
            )
            .into());
        }
        let mut db = self.client().await?;
        let tx = db
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .start()
            .await?;
        let snap = snapshot(&tx, project, Lens::default()).await?;
        if snap.pending + snap.failed > 0 || snap.evidence.is_empty() {
            return Err(
                LabError::Conflict("Cannot plan without current, processed evidence.").into(),
            );
        }
        let mut dependencies = BTreeMap::new();
        for key in keys {
            let basis = match snap.answers.iter().find(|a| a.key == *key) {
                Some(a) if a.status == Status::Confirmed => Basis::Confirmed(support(a)),
                None if key == "blocker"
                    && snap.evidence.iter().all(|e| !e.claims.is_empty())
                    && full_coverage(&tx, project).await? =>
                {
                    Basis::NoRecordedBlocker(coverage(&snap))
                }
                _ => {
                    return Err(LabError::Conflict(
                        "The plan needs a confirmed decision or a clear blocker check.",
                    )
                    .into());
                }
            };
            dependencies.insert(key.clone(), basis);
        }
        if tx
            .execute(
                "INSERT INTO gm.tasks(project,task_id,steps,dependencies) VALUES($1,$2,$3,$4)
             ON CONFLICT DO NOTHING",
                &[&project, &task, &steps, &Json(&dependencies)],
            )
            .await?
            == 0
        {
            let same: bool = tx
                .query_one(
                    "SELECT steps=$3 AND dependencies=$4 FROM gm.tasks
                  WHERE project=$1 AND task_id=$2",
                    &[&project, &task, &steps, &Json(&dependencies)],
                )
                .await?
                .get(0);
            if !same {
                return Err(
                    LabError::Conflict("Task ID already used for a different plan.").into(),
                );
            }
        }
        let view = read_task(&tx, project, task, &snap).await?;
        tx.commit().await?;
        Ok(view)
    }

    pub async fn resume(&self, project: &str, task: &str) -> Result<Handoff> {
        valid_id(project)?;
        valid_id(task)?;
        let mut db = self.client().await?;
        let tx = db
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        let snap = snapshot(&tx, project, Lens::default()).await?;
        let view = read_task(&tx, project, task, &snap).await?;
        tx.commit().await?;
        Ok(view)
    }

    /// Serializes step receipts within a task. A retry of an already recorded
    /// step is a no-op even if its old evidence has since changed.
    pub async fn complete(&self, project: &str, task: &str, step: &str) -> Result<bool> {
        valid_id(project)?;
        valid_id(task)?;
        valid_id(step)?;
        let mut db = self.client().await?;
        let tx = db.transaction().await?;
        tx.query_opt(
            "SELECT task_id FROM gm.tasks WHERE project=$1 AND task_id=$2 FOR UPDATE",
            &[&project, &task],
        )
        .await?
        .ok_or(LabError::NoTask)?;
        let snap = snapshot(&tx, project, Lens::default()).await?;
        let view = read_task(&tx, project, task, &snap).await?;
        if view.completed.iter().any(|s| s == step) {
            return Ok(false);
        }
        if view.next_step.as_deref() != Some(step) {
            return Err(LabError::Conflict(
                "That step is out of order or depends on a decision that needs review.",
            )
            .into());
        }
        let saved = tx
            .execute(
                "INSERT INTO gm.completed_steps(project,task_id,step)
                      VALUES($1,$2,$3) ON CONFLICT DO NOTHING",
                &[&project, &task, &step],
            )
            .await?;
        tx.commit().await?;
        Ok(saved == 1)
    }
}

async fn read_task(
    tx: &Transaction<'_>,
    project: &str,
    task: &str,
    s: &Snapshot,
) -> Result<Handoff> {
    let row = tx
        .query_opt(
            "SELECT steps,dependencies,planned_at,ARRAY(
                         SELECT step FROM gm.completed_steps WHERE project=$1 AND task_id=$2)
                         FROM gm.tasks WHERE project=$1 AND task_id=$2",
            &[&project, &task],
        )
        .await?
        .ok_or(LabError::NoTask)?;
    let steps: Vec<String> = row.try_get(0)?;
    let Json(dependencies): Json<BTreeMap<String, Basis>> = row.try_get(1)?;
    let completed_set: Vec<String> = row.try_get(3)?;
    let (completed, remaining): (Vec<_>, Vec<_>) =
        steps.into_iter().partition(|s| completed_set.contains(s));
    let full = !dependencies.contains_key("blocker") || full_coverage(tx, project).await?;
    let review: BTreeMap<_, _> = dependencies
        .iter()
        .map(|(k, v)| (k.clone(), check(k, v, s, full)))
        .collect();
    let next_step = if review.values().all(|v| *v == Review::Unchanged) {
        remaining.first().cloned()
    } else {
        None
    };
    let current = s
        .answers
        .iter()
        .filter(|a| dependencies.contains_key(&a.key))
        .cloned()
        .collect();
    Ok(Handoff {
        project: project.into(),
        task_id: task.into(),
        planned_at: row.try_get(2)?,
        completed,
        remaining,
        review,
        next_step,
        current,
    })
}
