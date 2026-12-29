//! Same-project handoffs while another message is in the worker queue.
use anyhow::Result;
use chrono::NaiveDate;
use greg_memory::{
    handoff::Review,
    intake::{Action, Session},
    model::*,
    store::Store,
};
use serde_json::json;

fn message(project: &str, source: &str, text: &str) -> Capture {
    let day = NaiveDate::from_ymd_opt(
        2027,
        1,
        if source == "db" || source == "lang" {
            2
        } else {
            3
        },
    )
    .unwrap();
    Capture {
        request_id: source.to_owned(),
        origin: None,
        message: Message {
            project: project.into(),
            source_id: source.to_owned(),
            revision: 1,
            speaker: "Riley".into(),
            role: Role::Lead,
            text: text.into(),
            said_on: day,
            learned_on: day,
        },
    }
}

async fn setup(project: &str) -> Result<Store> {
    assert!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    db.capture(message(project, "lang", "We chose Rust for this project."))
        .await?;
    db.capture(message(project, "db", "We chose FernDB as the database."))
        .await?;
    db.drain().await?;
    for key in ["language", "database", "blocker"] {
        db.plan(project, key, &[key.into()], &["prepare".into()])
            .await?;
    }
    Ok(db)
}

async fn held(db: &Store, project: &str, task: &str) -> Result<()> {
    let view = db.resume(project, task).await?;
    assert!(view.current.is_empty() && view.next_step.is_none());
    assert!(db.complete(project, task, "prepare").await.is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn only_a_proven_independent_task_can_advance_during_processing() -> Result<()> {
    let p = "pending-isolation";
    let db = setup(p).await?;
    db.capture(message(p, "switch", "We changed the database to BirchDB."))
        .await?;
    held(&db, p, "database").await?;
    held(&db, p, "blocker").await?;
    assert!(
        db.plan(p, "new", &["language".into()], &["prepare".into()])
            .await
            .is_err()
    );
    let view = db.resume(p, "language").await?;
    assert_eq!(view.review["language"], Review::Unchanged);
    assert_eq!(view.next_step.as_deref(), Some("prepare"));
    assert_eq!(view.current.len(), 1);
    assert_eq!(view.current[0].value.as_deref(), Some("Rust"));
    assert_eq!(view.current[0].citations[0].source_id, "lang");
    for restricted in ["FernDB", "BirchDB", "switch"] {
        assert!(!serde_json::to_string(&view)?.contains(restricted));
    }
    // Neither checking nor recording the independent step publishes the queued facts.
    db.capture(message(p, "engine", "We chose Cedar as the memory engine."))
        .await?;
    assert!(db.complete(p, "language", "prepare").await?);
    assert!(!db.complete(p, "language", "prepare").await?);
    let global = db.recall(p, Lens::default()).await?;
    assert_eq!(global.pending, 2);
    assert!(global.answers.is_empty() && global.summary.is_empty());
    assert_eq!(global.evidence.len(), 2);
    db.drain().await?;
    assert_eq!(db.resume(p, "language").await?.completed, ["prepare"]);
    assert_eq!(
        db.resume(p, "database").await?.review["database"],
        Review::Changed
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn ambiguous_or_partial_evidence_cannot_clear_a_dependency() -> Result<()> {
    let p = "pending-uncertain";
    let db = setup(p).await?;
    db.capture(message(p, "known", "We chose Cedar as the memory engine."))
        .await?;
    assert!(db.resume(p, "language").await?.next_step.is_some());
    for (index, text) in [
        "We changed the language to Ruby.",
        "Waiting to hear about the compiler.",
        "We chose BirchDB as the database.", // conflicts with FernDB
        "We changed the database to BirchDB. Stop that build.",
        "We changed the database to BirchDB because Rust may be dropped.",
        "We chose PostgreSQL and Python.",
        "I meant January 11 all along.",
        "We haven't chosen a language yet.",
        "I chose Postgres for Project Luna.",
        "Blocker: Stop deployment.",
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("ambiguous-{index}");
        db.capture(message(p, &id, text)).await?;
        held(&db, p, "language").await?;
        db.revoke(p, &id).await?;
    }
    let mut revision = message(p, "lang", "We changed the database to BirchDB.");
    revision.request_id = "edit-old-language".into();
    revision.message.revision = 2;
    db.capture(revision).await?;
    held(&db, p, "language").await?;
    db.drain().await?;
    assert_eq!(
        db.resume(p, "language").await?.review["language"],
        Review::Unavailable
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn an_existing_reason_or_compound_decision_can_link_two_choices() -> Result<()> {
    assert!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    for (p, original) in [
        (
            "linked-reason",
            "We chose Rust because it works with FernDB.",
        ),
        ("linked-choices", "We chose Rust and PostgreSQL."),
    ] {
        db.capture(message(p, "lang", original)).await?;
        db.drain().await?;
        db.plan(p, "language", &["language".into()], &["prepare".into()])
            .await?;
        db.capture(message(p, "switch", "We changed the database to BirchDB."))
            .await?;
        held(&db, p, "language").await?;
        db.drain().await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn excluded_dialogue_invalidates_negative_checks_and_a_gap_holds_every_task() -> Result<()> {
    assert!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    let p = "sim-coverage-handoff";
    let session = Session {
        project: p,
        id: "fiction-coverage-handoff",
        projectless: false,
    };
    let at = "2027-01-03T11:00:00Z".parse()?;
    let hook = json!({
        "session_id":session.id, "turn_id":"choice", "cwd":"/demo/Atlas",
        "hook_event_name":"UserPromptSubmit", "prompt":"We chose Rust."
    });
    session
        .apply(&db, Action::Hook(&serde_json::to_vec(&hook)?, at))
        .await?;
    db.drain().await?;
    for key in ["language", "blocker"] {
        db.plan(p, key, &[key.into()], &["prepare".into()]).await?;
    }
    session.apply(&db, Action::Pause).await?;
    assert_eq!(
        db.resume(p, "blocker").await?.review["blocker"],
        Review::Incomplete
    );
    assert!(db.complete(p, "blocker", "prepare").await.is_err());
    assert!(
        db.plan(p, "new-negative", &["blocker".into()], &["prepare".into()])
            .await
            .is_err()
    );
    let header = json!({"type":"session_meta","payload":{
        "id":session.id, "thread_source":"user", "originator":"Codex Desktop", "cwd":"/demo/Atlas"
    }});
    let snapshot = format!("{header}\n");
    session
        .apply(&db, Action::Resume(snapshot.as_bytes(), at))
        .await?;
    let partial = format!("{snapshot}{{\"type\":");
    session
        .apply(&db, Action::Sync(partial.as_bytes(), at))
        .await?;
    assert!(db.recall(p, Lens::default()).await?.awaiting_transcript);
    held(&db, p, "language").await?;
    assert!(
        db.plan(p, "new-positive", &["language".into()], &["prepare".into()])
            .await
            .is_err()
    );
    Ok(())
}
