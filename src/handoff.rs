//! Re-evaluate a fictional task against today's permitted evidence. A step
//! receipt records a fact inside the lab, never permission for an external action.
use crate::{
    extract::extract,
    model::{Answer, Evidence, Kind, Lens, Message, Role, Snapshot, SourceRef, Status},
    resolve::resolve_visible,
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

/// Without an explicit state, a null next step can look like missing data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Ready,
    Processing,
    PausedForReview,
    Superseded,
    Complete,
}

#[derive(Debug, Serialize)]
pub struct Handoff {
    pub state: TaskState,
    pub project: String,
    pub task_id: String,
    pub planned_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded_by: Option<String>,
    pub completed: Vec<String>,
    pub remaining: Vec<String>,
    pub review: BTreeMap<String, Review>,
    /// Exact evidence behind the original plan, only for a changed or
    /// disputed choice whose entire original basis is still readable.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub planned_sources: BTreeMap<String, BTreeSet<SourceRef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision_question: Option<String>,
    pub next_step: Option<String>,
    pub current: Vec<Answer>,
}

#[derive(Debug, Serialize)]
pub struct WorkPage {
    pub tasks: Vec<WorkItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
}

/// Discovery exposes progress and holds. Retrieve evidence by resuming the task.
#[derive(Debug, Serialize)]
pub struct WorkItem {
    pub state: TaskState,
    pub project: String,
    pub task_id: String,
    pub completed_count: usize,
    pub remaining_count: usize,
    pub review: BTreeMap<String, Review>,
    pub next_step: Option<String>,
}

/// A task ID may have a different meaning in each project. Even the last
/// directory page is a list of candidates, never a decision to advance.
pub fn ambiguous_task(task: &str, projects: &[Handoff]) -> serde_json::Value {
    serde_json::json!({
        "ambiguous":true, "task_id":task, "next_step":null,
        "project_ids":projects.iter().map(|p| &p.project).collect::<Vec<_>>(),
        "message":"This task ID occurs in multiple projects. Specify the project before continuing."
    })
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
    Ok(tx
        .query_one(
            "SELECT NOT EXISTS (SELECT FROM gm.origins WHERE project=$1
             AND (revoked_at IS NOT NULL OR forgotten_at IS NOT NULL))",
            &[&project],
        )
        .await?
        .try_get(0)?)
}

// Paused and filtered slots survive replay. A new user prompt could change
// a decision even when none of its words can be retained. A skipped assistant
// reply cannot replace a lead's choice. Count within this snapshot so late
// deliveries, restarts and fictional clocks cannot move the boundary.
async fn excluded_prompts(tx: &Transaction<'_>, s: &Snapshot) -> Result<i64> {
    if !s.excluded {
        return Ok(0);
    }
    Ok(tx
        .query_one(
            "SELECT count(*) FROM gm.intake_sessions i JOIN gm.intake_slots k USING(session_id)
             WHERE i.project=$1 AND k.part='prompt' AND k.state IN ('paused','filtered')",
            &[&s.project],
        )
        .await?
        .try_get(0)?)
}

const CHOICES: [&str; 3] = ["language", "database", "engine"];

// The extractor can skip unknown sentences or retain an arbitrary reason.
// Neither proves that the whole message describes a single choice.
fn sole_choice(e: &Evidence) -> Option<&str> {
    let [claim] = e.claims.as_slice() else {
        return None;
    };
    let body = e.message.text.trim();
    (e.message.role == Role::Lead
        && !body
            .strip_suffix('.')
            .unwrap_or(body)
            .contains(['.', '!', '?'])
        && CHOICES.contains(&claim.key.as_str())
        && matches!(claim.kind, Kind::Decision | Kind::Change | Kind::Resolution)
        && claim.reason.is_none()
        && claim.effective_on.is_none())
    .then_some(claim.key.as_str())
}

// For technical choices, a confirmed answer already means the active values
// agree, including aliases such as Postgres and PostgreSQL. Keep every source
// revision the plan depended on. Only a plain restatement by the same lead
// may add support without changing the plan.
fn same_support(a: &Answer, before: &BTreeSet<SourceRef>, s: &Snapshot) -> bool {
    let mut current = support(a);
    if current == *before {
        return true;
    }
    if s.excluded
        || !CHOICES.contains(&a.key.as_str())
        || before.is_empty()
        || !before.is_subset(&current)
        || a.citations.iter().any(|c| c.kind == Kind::Correction)
    {
        return false;
    }
    let mut authority = None;
    for e in &s.evidence {
        let source = SourceRef {
            source_id: e.message.source_id.clone(),
            revision: e.message.revision,
        };
        if !current.remove(&source) {
            continue;
        }
        let m = &e.message;
        let Some(lead) = e.origin.author(&m.project, &m.source_id, &m.speaker) else {
            return false;
        };
        if e.message.role != Role::Lead || authority.is_some_and(|prior| prior != lead) {
            return false;
        }
        authority = Some(lead);
        if !before.contains(&source)
            && (source.revision != 1
                || sole_choice(e) != Some(a.key.as_str())
                || e.claims[0].kind != Kind::Decision)
        {
            return false;
        }
    }
    current.is_empty()
}

// A ready task can continue through a simple unrelated technology choice.
// Project-wide recall stays withheld. A pending edit could remove an earlier
// dependency even if the new words concern something else, so never guess.
async fn independent_answers(
    tx: &Transaction<'_>,
    s: &Snapshot,
    dependencies: &BTreeMap<String, Basis>,
) -> Result<Vec<Answer>> {
    if s.excluded || !dependencies.keys().all(|k| CHOICES.contains(&k.as_str())) {
        return Ok(vec![]);
    }
    // Keep this foreground proof bounded. There are at most two other
    // independent keys. Leave multiple updates to one key for the worker.
    if s.pending + dependencies.len() > CHOICES.len() {
        return Ok(vec![]);
    }
    // A stored decision may itself be coupled to another choice ("because
    // of our database"). Check its original wording before separating them.
    let endings = crate::graph::endings(tx, &s.project, &s.lens, &s.evidence).await?;
    let (resolved, _) = resolve_visible(&s.evidence, &s.lens, &endings);
    // A dispute elsewhere can coexist with a proven independent task.
    // Check its source wording too. A reason or compound claim could tie them.
    let (disputes, mut ready): (Vec<_>, Vec<_>) = resolved
        .into_iter()
        .partition(|a| a.status == Status::Conflict);
    ready.retain(|a| dependencies.contains_key(&a.key));
    if ready.len() != dependencies.len()
        || ready.iter().any(|a| {
            !matches!(&dependencies[&a.key], Basis::Confirmed(before)
            if a.status == Status::Confirmed && same_support(a, before, s))
        })
    {
        return Ok(vec![]);
    }
    let supporting: BTreeSet<_> = ready
        .iter()
        .chain(&disputes)
        .flat_map(|a| a.citations.iter().map(|c| c.source_id.as_str()))
        .collect();
    if s.evidence.iter().any(|e| {
        (!disputes.is_empty() && e.claims.is_empty())
            || (supporting.contains(e.message.source_id.as_str()) && sole_choice(e).is_none())
    }) {
        return Ok(vec![]);
    }
    let rows = tx.query(
        "SELECT s.source_id, s.body, s.said_on, s.learned_on, o.speaker, l.location
         FROM gm.sources s JOIN gm.origins o USING(project,source_id)
         JOIN gm.locations l ON (l.project,l.source_id)=(s.project,s.source_id) AND l.revision IS NULL
         WHERE s.project=$1 AND s.state='pending' AND o.role='lead'
           AND o.revoked_at IS NULL AND o.forgotten_at IS NULL
           AND s.revision=1 AND NOT EXISTS (SELECT FROM gm.sources r
              WHERE (r.project,r.source_id)=(s.project,s.source_id) AND r.revision<>1)
         LIMIT 3", &[&s.project]).await?;
    // Every candidate is a visible first and only revision, so an exact
    // count also rules out pending edits, other speakers and rebuilds.
    if rows.len() != s.pending {
        return Ok(vec![]);
    }
    let mut seen = BTreeSet::new();
    let mut trial = s.evidence.clone();
    for row in rows {
        let message = Message {
            // An empty display name makes the existing extractor reject
            // explicitly named project scopes, including fixture aliases.
            project: String::new(),
            source_id: row.try_get(0)?,
            revision: 1,
            text: row.try_get(1)?,
            said_on: row.try_get(2)?,
            learned_on: row.try_get(3)?,
            role: Role::Lead,
            speaker: row.try_get(4)?,
        };
        let candidate = Evidence {
            claims: extract(&message),
            message,
            origin: row.try_get::<_, Json<_>>(5)?.0,
            references: vec![],
        };
        let Some(topic) = sole_choice(&candidate) else {
            return Ok(vec![]);
        };
        if dependencies.contains_key(topic) || !seen.insert(topic.to_owned()) {
            return Ok(vec![]);
        }
        trial.push(candidate);
    }
    let (mut projected, _) = resolve_visible(&trial, &s.lens, &endings);
    // Leave any new or altered dispute to the worker.
    if projected
        .iter()
        .any(|a| a.status == Status::Conflict && !disputes.contains(a))
    {
        return Ok(vec![]);
    }
    projected.retain(|a| dependencies.contains_key(&a.key));
    if ready != projected {
        return Ok(vec![]);
    }
    // Return only previously processed evidence. The normal dependency
    // check compares its exact source revisions with those used at planning.
    Ok(ready)
}

fn check(answer: Option<&Answer>, basis: &Basis, s: &Snapshot, full: bool) -> Review {
    if s.pending > 0 && answer.is_none() {
        return Review::Processing;
    }
    match basis {
        Basis::Confirmed(before) => match answer {
            Some(a) if a.status == Status::Conflict => Review::Disputed,
            Some(a) if a.status == Status::Confirmed => {
                if same_support(a, before, s) {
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

// Ask only about a live conflict on this task. A citation may refer to an
// earlier correction or promise, so never turn its value into an option.
fn decision_question(state: TaskState, review: &BTreeMap<String, Review>) -> Option<String> {
    if state != TaskState::PausedForReview
        || review.values().any(|v| {
            matches!(
                v,
                Review::Processing | Review::Unavailable | Review::Incomplete | Review::Blocked
            )
        })
    {
        return None;
    }
    let (key, _) = review.iter().find(|(_, v)| **v == Review::Disputed)?;
    let question = match key.as_str() {
        "database" => "Which database should this project use?",
        "language" => "Which programming language should this project use?",
        "engine" => "Which memory engine should this project use?",
        "default.language" => "Which language should be the default?",
        "default.language.new_services" => "Which language should new services use by default?",
        "default.language.new_projects" => "Which language should new projects use by default?",
        "migration.owner" => "Who owns the migration?",
        "migration.deadline" => "When is the migration due?",
        "migration.status" => "Is the migration complete?",
        _ => return None,
    };
    Some(question.into())
}

// A replacement can only cover the work left in a plan whose changed
// evidence is still visible. Receipts stay on the task that earned them.
fn can_replace(old: &Handoff, dependencies: &BTreeMap<String, Basis>, steps: &[String]) -> bool {
    old.state == TaskState::PausedForReview
        && old.remaining == steps
        && old.review.keys().eq(dependencies.keys())
        && old.review.values().any(|r| *r == Review::Changed)
        && old.review.iter().all(|(key, review)| match review {
            Review::Unchanged => true,
            Review::Changed => {
                old.planned_sources.contains_key(key)
                    && matches!(dependencies[key], Basis::Confirmed(_))
            }
            _ => false,
        })
}

impl Store {
    // Acquire in stable order before taking a repeatable-read snapshot.
    // Waiting on a task row inside that snapshot could miss a newly committed
    // step in another table. Each operation owns a fresh connection and
    // closing it releases these session locks, including on early returns.
    async fn task_writer(
        &self,
        project: &str,
        task: &str,
        prior: Option<&str>,
    ) -> Result<tokio_postgres::Client> {
        let db = self.client().await?;
        for id in prior.into_iter().chain([task]).collect::<BTreeSet<_>>() {
            db.query_one(
                "SELECT pg_advisory_lock(hashtext($1),hashtext($2))",
                &[&project, &id],
            )
            .await?;
        }
        Ok(db)
    }

    /// Record the scope and source versions behind an ordered list of fictional steps.
    pub async fn plan(
        &self,
        project: &str,
        task: &str,
        keys: &[String],
        steps: &[String],
    ) -> Result<Handoff> {
        self.plan_with_predecessor(project, task, keys, steps, None)
            .await
    }

    pub async fn plan_with_predecessor(
        &self,
        project: &str,
        task: &str,
        keys: &[String],
        steps: &[String],
        supersedes: Option<&str>,
    ) -> Result<Handoff> {
        valid_id(project)?;
        valid_id(task)?;
        if let Some(old) = supersedes {
            valid_id(old)?;
            if old == task {
                return Err(LabError::Invalid("Give the replacement a new task ID.").into());
            }
        }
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
        let mut db = self.task_writer(project, task, supersedes).await?;
        let tx = db
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .start()
            .await?;
        let snap = snapshot(&tx, project, Lens::default()).await?;
        if snap.pending + snap.failed > 0 || snap.awaiting_transcript || snap.evidence.is_empty() {
            return Err(
                LabError::Conflict("Cannot plan without current, processed evidence.").into(),
            );
        }
        let mut dependencies = BTreeMap::new();
        for key in keys {
            let basis = match snap.answers.iter().find(|a| a.key == *key) {
                Some(a) if a.status == Status::Confirmed => Basis::Confirmed(support(a)),
                None if key == "blocker"
                    && !snap.excluded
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
        if let Some(old) = supersedes {
            let previous = read_task(&tx, project, old, &snap).await?;
            if previous.superseded_by.as_deref() != Some(task)
                && !can_replace(&previous, &dependencies, steps)
            {
                return Err(LabError::Conflict(
                    "Replace only a paused plan with a visible, settled change. Keep its dependencies and remaining steps in order.",
                ).into());
            }
        }
        let excluded = excluded_prompts(&tx, &snap).await?;
        let inserted = tx
            .execute(
                "INSERT INTO gm.tasks(project,task_id,steps,dependencies,excluded_prompts,supersedes)
                 VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(project,task_id) DO NOTHING",
                &[&project, &task, &steps, &Json(&dependencies), &excluded, &supersedes],
            )
            .await?;
        let view = read_task(&tx, project, task, &snap).await?;
        if inserted == 0 {
            let row = tx
                .query_one(
                    "SELECT steps=$3 AND excluded_prompts=$4, dependencies FROM gm.tasks
                  WHERE project=$1 AND task_id=$2",
                    &[&project, &task, &steps, &excluded],
                )
                .await?;
            let Json(original): Json<BTreeMap<String, Basis>> = row.try_get(1)?;
            let same = row.try_get::<_, bool>(0)?
                && view.supersedes.as_deref() == supersedes
                && original.len() == dependencies.len()
                && dependencies
                    .iter()
                    .all(|(key, basis)| match original.get(key) {
                        Some(Basis::Confirmed(_)) => {
                            matches!(basis, Basis::Confirmed(_))
                                && view.review[key] == Review::Unchanged
                        }
                        Some(old) => old == basis,
                        None => false,
                    });
            if !same {
                return Err(
                    LabError::Conflict("Task ID already used for a different plan.").into(),
                );
            }
        }
        tx.commit().await?;
        Ok(view)
    }

    /// Review unfinished tasks against the same evidence and receipts as resume.
    pub async fn review_work(
        &self,
        project: Option<&str>,
        cursor: Option<&str>,
    ) -> Result<WorkPage> {
        const PAGE_SIZE: usize = 20;
        if let Some(id) = project {
            valid_id(id)?;
        }
        let (after_project, after_task) = if let Some(cursor) = cursor {
            let (id, task) = cursor
                .split_once(':')
                .ok_or(LabError::Invalid("Invalid work cursor."))?;
            valid_id(id)?;
            valid_id(task)?;
            if project.is_some_and(|scope| scope != id) {
                return Err(LabError::Invalid("Cursor does not match this project.").into());
            }
            (id, task)
        } else {
            ("", "")
        };
        let mut db = self.client().await?;
        let tx = db
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        let rows = tx
            .query(
                "SELECT t.project,t.task_id FROM gm.tasks t
                 WHERE ($1::text IS NULL OR t.project=$1)
                   AND (t.project,t.task_id)>($2,$3)
                   AND NOT EXISTS (SELECT FROM gm.tasks newer
                       WHERE (newer.project,newer.supersedes)=(t.project,t.task_id))
                   AND cardinality(t.steps) > (
                       SELECT count(*) FROM gm.completed_steps c
                       WHERE (c.project,c.task_id)=(t.project,t.task_id) AND c.step=ANY(t.steps))
                 ORDER BY t.project,t.task_id LIMIT $4",
                &[
                    &project,
                    &after_project,
                    &after_task,
                    &((PAGE_SIZE + 1) as i64),
                ],
            )
            .await?;
        let page = &rows[..rows.len().min(PAGE_SIZE)];
        let mut tasks = Vec::with_capacity(page.len());
        for group in page.chunk_by(|a, b| a.get::<_, &str>(0) == b.get::<_, &str>(0)) {
            let id = group[0].try_get(0)?;
            let snap = snapshot(&tx, id, Lens::default()).await?;
            for row in group {
                let view = read_task(&tx, id, row.try_get(1)?, &snap).await?;
                tasks.push(WorkItem {
                    state: view.state,
                    project: view.project,
                    task_id: view.task_id,
                    completed_count: view.completed.len(),
                    remaining_count: view.remaining.len(),
                    review: view.review,
                    next_step: view.next_step,
                });
            }
        }
        tx.commit().await?;
        let next_cursor = if rows.len() > PAGE_SIZE {
            tasks.last().map(|t| format!("{}:{}", t.project, t.task_id))
        } else {
            None
        };
        Ok(WorkPage { tasks, next_cursor })
    }

    /// Look up a task without guessing a project. The list of candidates and
    /// the evidence supporting each handoff come from the same transaction.
    pub async fn resume_all(&self, task: &str) -> Result<Vec<Handoff>> {
        valid_id(task)?;
        let mut db = self.client().await?;
        let tx = db
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await?;
        let mut views = Vec::new();
        for row in tx
            .query(
                "SELECT project FROM gm.tasks WHERE task_id=$1 ORDER BY project",
                &[&task],
            )
            .await?
        {
            let id: &str = row.try_get(0)?;
            let snap = snapshot(&tx, id, Lens::default()).await?;
            views.push(read_task(&tx, id, task, &snap).await?);
        }
        tx.commit().await?;
        Ok(views)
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
        let mut db = self.task_writer(project, task, None).await?;
        // The visibility check, pending rows and decision must share one
        // snapshot even if a worker finishes between the queries.
        let tx = db
            .build_transaction()
            .isolation_level(IsolationLevel::RepeatableRead)
            .start()
            .await?;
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
                 SELECT step FROM gm.completed_steps WHERE project=$1 AND task_id=$2),
                 excluded_prompts, supersedes,
                 (SELECT task_id FROM gm.tasks WHERE project=$1 AND supersedes=$2)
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
    let full = !dependencies.contains_key("blocker")
        || (!s.excluded && full_coverage(tx, project).await?);
    let new_gap = row.try_get::<_, i64>(4)? != excluded_prompts(tx, s).await?;
    let incomplete = new_gap || s.awaiting_transcript || s.failed > 0;
    let current = if incomplete {
        vec![]
    } else if s.pending > 0 {
        independent_answers(tx, s, &dependencies).await?
    } else {
        s.answers
            .iter()
            .filter(|a| dependencies.contains_key(&a.key))
            .cloned()
            .collect()
    };
    let review: BTreeMap<_, _> = dependencies
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                if incomplete {
                    Review::Incomplete
                } else {
                    check(current.iter().find(|a| a.key == *k), v, s, full)
                },
            )
        })
        .collect();
    let mut planned_sources = BTreeMap::new();
    if s.pending == 0
        && review
            .values()
            .any(|v| matches!(v, Review::Changed | Review::Disputed))
    {
        // Historical versions share origin visibility. A revised original
        // can be traced by its exact earlier revision. Never expose even the
        // ID of a dormant or inaccessible source through a task.
        let visible: BTreeMap<_, _> = s
            .evidence
            .iter()
            .map(|e| (e.message.source_id.as_str(), e.message.revision))
            .collect();
        for (key, basis) in &dependencies {
            if matches!(review[key], Review::Changed | Review::Disputed)
                && let Basis::Confirmed(sources) = basis
                && sources.iter().all(|source| {
                    visible
                        .get(source.source_id.as_str())
                        .is_some_and(|latest| *latest >= source.revision)
                })
            {
                planned_sources.insert(key.clone(), sources.clone());
            }
        }
    }
    let superseded_by: Option<String> = row.try_get(6)?;
    let state = if superseded_by.is_some() {
        TaskState::Superseded
    } else if remaining.is_empty() {
        TaskState::Complete
    } else if review.values().all(|v| *v == Review::Unchanged) {
        TaskState::Ready
    } else if review
        .values()
        .all(|v| matches!(v, Review::Unchanged | Review::Processing))
    {
        TaskState::Processing
    } else {
        TaskState::PausedForReview
    };
    let next_step = remaining
        .first()
        .filter(|_| state == TaskState::Ready)
        .cloned();
    Ok(Handoff {
        state,
        project: project.into(),
        task_id: task.into(),
        planned_at: row.try_get(2)?,
        supersedes: row.try_get(5)?,
        superseded_by,
        completed,
        remaining,
        decision_question: decision_question(state, &review),
        planned_sources,
        review,
        next_step,
        current,
    })
}
