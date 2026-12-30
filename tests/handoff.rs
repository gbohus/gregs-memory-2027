//! The lab records receipts. It does not perform real-world actions.
use anyhow::Result;
use chrono::NaiveDate;
use greg_memory::{handoff::Review, model::*, store::Store};
use std::sync::Arc;
use tokio::{sync::Barrier, task::JoinSet};

async fn setup(project: &str) -> Result<Store> {
    assert!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    db.capture(say(project, "A", 2, "We chose FernDB as the database."))
        .await?;
    db.capture(say(project, "B", 3, "We chose Rust for this project."))
        .await?;
    db.drain().await?;
    Ok(db)
}
fn say(project: &str, id: &str, day: u32, body: &str) -> Capture {
    let day = NaiveDate::from_ymd_opt(2027, 1, day).unwrap();
    Capture {
        request_id: id.into(),
        origin: None,
        message: Message {
            project: project.into(),
            source_id: id.into(),
            speaker: "Alex".into(),
            role: Role::Lead,
            revision: 1,
            said_on: day,
            learned_on: day,
            text: body.into(),
        },
    }
}
fn steps() -> Vec<String> {
    vec!["inventory".into(), "prepare".into()]
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn corroboration_keeps_progress_without_replacing_the_planned_source() -> Result<()> {
    let p = "corroboration";
    let db = setup(p).await?;
    let keys = ["language".into()];
    let original = db.plan(p, "build", &keys, &steps()).await?;
    db.complete(p, "build", "inventory").await?;
    db.capture(say(p, "C", 4, "We chose RUST.")).await?;
    db.drain().await?;
    let resumed = db.resume(p, "build").await?;
    assert_eq!(resumed.current[0].citations.len(), 2);
    assert_eq!(resumed.next_step.as_deref(), Some("prepare"));
    let retry = db.plan(p, "build", &keys, &steps()).await?;
    assert_eq!(retry.planned_at, original.planned_at);
    assert_eq!(retry.completed, ["inventory"]);

    // A retry must not turn a later restatement into the source of the plan.
    db.revoke(p, "B").await?;
    let changed = db.resume(p, "build").await?;
    assert_eq!(changed.review["language"], Review::Changed);
    assert!(changed.planned_sources.is_empty());
    assert!(changed.next_step.is_none());
    assert!(db.plan(p, "build", &keys, &steps()).await.is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn only_dependent_plans_pause_and_old_values_stay_hidden() -> Result<()> {
    let p = "tent";
    let db = setup(p).await?;
    let plan = db
        .plan(p, "storage", &["database".into()], &steps())
        .await?;
    assert_eq!(plan.next_step.as_deref(), Some("inventory"));
    db.plan(p, "format", &["language".into()], &steps()).await?;
    assert!(db.complete(p, "storage", "prepare").await.is_err());
    assert!(db.complete(p, "storage", "inventory").await?);
    assert!(
        db.plan(p, "storage", &["language".into()], &steps())
            .await
            .is_err()
    );
    assert!(db.resume("other", "storage").await.is_err());
    db.capture(say(p, "C", 4, "We changed the database to BirchDB."))
        .await?;
    let waiting = db.resume(p, "storage").await?;
    assert_eq!(waiting.review["database"], Review::Processing);
    assert!(waiting.decision_question.is_none());
    assert!(waiting.next_step.is_none() && waiting.current.is_empty());
    db.drain().await?;
    let fresh = Store::connect().await?;
    let changed = fresh.resume(p, "storage").await?;
    assert_eq!(changed.review["database"], Review::Changed);
    assert_eq!(changed.current[0].value.as_deref(), Some("BirchDB"));
    assert_eq!(changed.completed, ["inventory"]);
    assert_eq!(changed.remaining, ["prepare"]);
    assert!(changed.next_step.is_none());
    assert!(!fresh.complete(p, "storage", "inventory").await?);
    assert!(fresh.complete(p, "storage", "prepare").await.is_err());
    assert_eq!(
        fresh.resume(p, "format").await?.next_step.as_deref(),
        Some("inventory")
    );
    // Current decisions and historical evidence both stay scoped.
    let old = fresh
        .recall(
            p,
            Lens {
                as_of: NaiveDate::from_ymd_opt(2027, 1, 3),
                known_by: None,
            },
        )
        .await?;
    assert_eq!(old.answers[0].value.as_deref(), Some("FernDB"));
    let mut challenge = say(p, "D", 5, "We chose AspenDB as the database.");
    challenge.message.speaker = "Charlie".into();
    db.capture(challenge).await?;
    db.drain().await?;
    let disputed = fresh.resume(p, "storage").await?;
    assert_eq!(disputed.review["database"], Review::Disputed);
    let question = disputed
        .decision_question
        .expect("unresolved database choice");
    assert!(question.contains("database"));
    assert_eq!(question.matches('?').count(), 1);
    for option in ["FernDB", "BirchDB", "AspenDB"] {
        assert!(!question.contains(option));
    }
    assert!(fresh.complete(p, "storage", "prepare").await.is_err());
    // The language task is independent of both the disputed database and
    // the incoming engine decision. The queued words must stay out of it.
    db.capture(say(p, "engine", 6, "I chose Cedar as the memory engine."))
        .await?;
    let independent = fresh.resume(p, "format").await?;
    assert_eq!(independent.current.len(), 1);
    assert_eq!(independent.current[0].value.as_deref(), Some("Rust"));
    assert!(fresh.complete(p, "format", "inventory").await?);
    db.drain().await?;

    db.capture(say(p, "E", 7, "PineDB is my final database choice."))
        .await?;
    db.drain().await?;
    let settled = fresh.resume(p, "storage").await?;
    assert_eq!(settled.current[0].value.as_deref(), Some("PineDB"));
    assert!(settled.decision_question.is_none());
    // The choice is settled, but the old plan still depended on FernDB.
    assert_eq!(settled.review["database"], Review::Changed);
    assert!(settled.next_step.is_none());
    for key in ["A", "C", "D", "E"] {
        db.revoke(p, key).await?;
    }
    let hidden = fresh.resume(p, "storage").await?;
    assert_eq!(hidden.review["database"], Review::Unavailable);
    assert!(hidden.decision_question.is_none());
    assert_eq!(hidden.completed, ["inventory"]);
    let reply = serde_json::to_string(&hidden)?;
    for secret in ["AspenDB", "FernDB", "BirchDB", "PineDB", "Charlie", "Alex"] {
        assert!(!reply.contains(secret));
    }
    assert!(db.complete(p, "format", "prepare").await?);
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn replacing_a_paused_plan_leaves_one_copy_of_the_remaining_work() -> Result<()> {
    use greg_memory::handoff::TaskState;
    let p = "replacement";
    let db = setup(p).await?;
    let keys = ["database".into()];
    let rest = ["prepare".into()];
    db.plan(p, "old", &keys, &steps()).await?;
    db.complete(p, "old", "inventory").await?;
    db.capture(say(p, "C", 4, "We changed the database to BirchDB."))
        .await?;
    db.drain().await?;

    // Neither a repeated step nor a hidden original qualifies for replacement.
    assert!(
        db.plan_with_predecessor(p, "new", &keys, &steps(), Some("old"))
            .await
            .is_err()
    );
    db.forget(p, "A").await?;
    assert!(
        db.plan_with_predecessor(p, "new", &keys, &rest, Some("old"))
            .await
            .is_err()
    );
    db.restore(p, "A").await?;
    let new = db
        .plan_with_predecessor(p, "new", &keys, &rest, Some("old"))
        .await?;
    assert_eq!(new.supersedes.as_deref(), Some("old"));
    assert!(new.completed.is_empty());
    let reader = Store::connect().await?;
    let open = reader.review_work(Some(p), None).await?;
    assert_eq!(open.tasks.len(), 1);
    assert_eq!(open.tasks[0].task_id, "new");
    assert!(db.complete(p, "new", "prepare").await?);
    assert!(reader.review_work(Some(p), None).await?.tasks.is_empty());

    // Losing access later must never reactivate the old plan.
    db.revoke(p, "C").await?;
    let old = reader.resume(p, "old").await?;
    assert_eq!(old.state, TaskState::Superseded);
    assert_eq!(old.superseded_by.as_deref(), Some("new"));
    assert_eq!(old.completed, ["inventory"]);
    assert!(old.next_step.is_none() && old.decision_question.is_none());
    assert!(db.complete(p, "old", "prepare").await.is_err());
    assert!(reader.review_work(Some(p), None).await?.tasks.is_empty());
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires scripts/lab test"]
async fn twenty_agents_can_record_each_step_only_once() -> Result<()> {
    let project = "ledger";
    let db = setup(project).await?;
    db.plan(project, "T1", &["language".into()], &steps())
        .await?;
    for step in ["inventory", "prepare"] {
        let start = Arc::new(Barrier::new(20));
        let mut set = JoinSet::new();
        for _ in 0..20 {
            let start = start.clone();
            let client = db.clone();
            set.spawn(async move {
                start.wait().await;
                client.complete(project, "T1", step).await
            });
        }
        let mut inserted = 0;
        while let Some(result) = set.join_next().await {
            inserted += usize::from(result??);
        }
        assert_eq!(inserted, 1);
    }
    let done = Store::connect().await?.resume(project, "T1").await?;
    assert_eq!(done.completed, steps());
    assert!(done.next_step.is_none() && done.remaining.is_empty());
    assert!(db.complete(project, "T1", "invented").await.is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn absence_is_a_scoped_observation_that_can_become_uncertain() -> Result<()> {
    let p = "bridge";
    let db = setup(p).await?;
    let plan = db.plan(p, "release", &["blocker".into()], &steps()).await?;
    assert_eq!(plan.review["blocker"], Review::Unchanged);
    db.capture(say(p, "C", 4, "I suggest Net 30 payment terms."))
        .await?;
    db.drain().await?;
    assert_eq!(
        db.resume(p, "release").await?.review["blocker"],
        Review::Unchanged
    );
    // A recognized choice in one sentence cannot clear an unparsed hold in another.
    db.plan(p, "storage", &["database".into()], &steps())
        .await?;
    db.capture(say(
        p,
        "update",
        4,
        "We chose Rust. Deployment is blocked pending approval.",
    ))
    .await?;
    db.drain().await?;
    let uncertain = db.resume(p, "release").await?;
    assert_eq!(uncertain.review["blocker"], Review::Incomplete);
    assert!(uncertain.next_step.is_none());
    assert!(db.complete(p, "release", "inventory").await.is_err());
    assert!(
        db.plan(p, "retry", &["blocker".into()], &steps())
            .await
            .is_err()
    );
    assert!(db.complete(p, "storage", "inventory").await?);

    // A fully understood multi-sentence revision restores coverage.
    let mut edit = say(
        p,
        "update",
        4,
        "We chose Rust. I suggest Net 30 payment terms.",
    );
    edit.message.revision = 2;
    edit.request_id = "clarified".into();
    db.capture(edit).await?;
    db.drain().await?;
    assert_eq!(
        db.resume(p, "release").await?.review["blocker"],
        Review::Unchanged
    );
    db.capture(say(p, "D", 5, "Blocker: Missing approval."))
        .await?;
    db.drain().await?;
    assert_eq!(
        db.resume(p, "release").await?.review["blocker"],
        Review::Blocked
    );
    db.revoke(p, "D").await?;
    let after = db.resume(p, "release").await?;
    assert_eq!(after.review["blocker"], Review::Incomplete);
    assert!(after.current.is_empty() && after.next_step.is_none());
    assert!(
        db.plan(p, "new", &["blocker".into()], &steps())
            .await
            .is_err()
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn a_question_keeps_a_choice_but_a_retraction_pauses_the_plan() -> Result<()> {
    let p = "review";
    let db = setup(p).await?;
    db.plan(p, "store", &["database".into()], &steps()).await?;
    db.capture(say(p, "q", 4, "Could we try LakeDB for the database?"))
        .await?;
    db.drain().await?;
    assert_eq!(
        db.resume(p, "store").await?.next_step.as_deref(),
        Some("inventory")
    );
    db.capture(say(p, "deny", 5, "We haven’t chosen a database yet."))
        .await?;
    db.drain().await?;
    let alert = db.resume(p, "store").await?;
    assert!(
        alert.next_step.is_none(),
        "reopened decision still authorizes a plan"
    );
    assert_eq!(alert.current[0].status, Status::Open);
    assert!(db.complete(p, "store", "inventory").await.is_err());
    let past = db
        .recall(
            p,
            Lens {
                as_of: Some(NaiveDate::from_ymd_opt(2027, 1, 4).unwrap()),
                known_by: None,
            },
        )
        .await?;
    assert_eq!(past.answers[0].value.as_deref(), Some("FernDB"));
    db.capture(say(p, "chosen", 6, "I chose RiverDB as the database."))
        .await?;
    db.drain().await?;
    let update = db.resume(p, "store").await?;
    assert_eq!(update.review["database"], Review::Changed);
    assert_eq!(update.current[0].value.as_deref(), Some("RiverDB"));
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn unrelated_persons_promise_cannot_become_the_owners_deadline() -> Result<()> {
    let p = "schedule";
    let db = setup(p).await?;
    db.capture(say(p, "owner", 4, "David owns the migration."))
        .await?;
    let mut promise = say(p, "other", 5, "I’ll migrate the app by January 8.");
    promise.message.role = Role::Participant;
    promise.message.speaker = "Brian".into();
    db.capture(promise).await?;
    db.drain().await?;
    let result = db.recall(p, Lens::default()).await?;
    let owner = result
        .answers
        .iter()
        .find(|a| a.key == "migration.owner")
        .unwrap();
    assert_eq!(owner.value.as_deref(), Some("David"));
    assert!(
        result
            .answers
            .iter()
            .all(|a| a.key != "migration.deadline" || a.status != Status::Confirmed)
    );
    assert!(
        db.plan(p, "follow", &["migration.deadline".into()], &steps())
            .await
            .is_err()
    );
    assert!(result.evidence.iter().any(|e| e.message.speaker == "Brian"));
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn standing_instructions_retain_scope_in_answers_and_summaries() -> Result<()> {
    let p = "defaults";
    let db = setup(p).await?;
    db.capture(say(p, "s", 4, "Use Rust by default for all new services."))
        .await?;
    db.capture(say(p, "p", 5, "Use Python by default for new projects."))
        .await?;
    db.drain().await?;
    let view = db.recall(p, Lens::default()).await?;
    for (scope, lang) in [("new services", "Rust"), ("new projects", "Python")] {
        let key = format!("default.language.{}", scope.replace(' ', "_"));
        assert!(view.answers.iter().any(|a| a.key == key
            && a.value.as_deref() == Some(lang)
            && a.status == Status::Confirmed));
        assert!(
            view.summary
                .iter()
                .any(|l| l.text.contains(scope) && l.text.contains(lang))
        );
    }
    db.capture(say(p, "s2", 6, "Use Python by default for new services."))
        .await?;
    db.drain().await?;
    let result = db.recall(p, Lens::default()).await?;
    assert!(
        result
            .answers
            .iter()
            .any(|a| a.key == "default.language.new_services" && a.status == Status::Conflict)
    );
    assert!(
        result
            .answers
            .iter()
            .any(|a| a.key == "default.language.new_projects" && a.status == Status::Confirmed)
    );
    Ok(())
}
