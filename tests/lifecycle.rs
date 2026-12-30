//! An earlier choice stays traceable without silently becoming current again.
use anyhow::{Result, ensure};
use chrono::NaiveDate;
use greg_memory::{
    model::{Answer, Capture, Lens, Message, Role, Status},
    store::Store,
};
use serde_json::{Value, json};

const PROJECT: &str = "lifecycle-orchard";
const A: &str = "orchard-initial";
const B: &str = "orchard-middle";
const C: &str = "orchard-final";
const MIDDLE: &str = "We changed the database to BeechfieldDB.";
const FINAL: &str = "We changed the database to CloverfieldDB.";

fn current_is_c(answers: &[Answer]) {
    let db = answers.iter().find(|a| a.key == "database").unwrap();
    assert_eq!(db.status, Status::Confirmed);
    assert_eq!(db.value.as_deref(), Some("CloverfieldDB"));
    assert_eq!(db.citations.len(), 1);
    assert_eq!(db.citations[0].source_id, C);
}

fn single_match<'a>(trace: &'a Value, source: &str) -> &'a Value {
    assert_eq!(trace["more"], false);
    let rows = trace["matches"].as_array().unwrap();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row["project"], PROJECT);
    assert_eq!(row["source_id"], source);
    assert_eq!(row["revision"], 1);
    row
}

async fn lab() -> Result<Store> {
    ensure!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    Ok(db)
}

fn say(project: &str, source: &str, day: u32, text: &str) -> Capture {
    let date = NaiveDate::from_ymd_opt(2027, 1, day).unwrap();
    Capture {
        request_id: source.into(),
        origin: None,
        message: Message {
            project: project.into(),
            source_id: source.into(),
            revision: 1,
            speaker: "Riley".into(),
            role: Role::Lead,
            text: text.into(),
            said_on: date,
            learned_on: date,
        },
    }
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn a_named_switch_waits_for_its_missing_predecessor() -> Result<()> {
    let db = lab().await?;
    let p = "unexplained-switch";
    db.capture(say(p, A, 2, "I chose PostgreSQL as the database."))
        .await?;
    db.drain().await?;
    db.plan(p, "build", &["database".into()], &["prepare".into()])
        .await?;
    db.capture(say(p, C, 4, "We switched from SQLite to MySQL."))
        .await?;
    db.drain().await?;
    let blocked = db.resume(p, "build").await?;
    assert!(blocked.next_step.is_none() && blocked.decision_question.is_some());
    let trace = db.trace_memory(Some(p), None, Some(A)).await?;
    assert_eq!(trace["matches"][0]["superseded_by"], json!([]));

    // The intervening decision arrives late. It explains the discrepancy
    // without asking the lead again or inventing a direct A to C switch.
    let mut middle = say(p, B, 3, "Actually, use SQLite instead.");
    middle.message.learned_on = NaiveDate::from_ymd_opt(2027, 1, 5).unwrap();
    db.capture(middle).await?;
    db.drain().await?;
    let revised = db.resume(p, "build").await?;
    assert!(revised.next_step.is_none() && revised.decision_question.is_none());
    assert_eq!(revised.current[0].value.as_deref(), Some("MySQL"));
    for (from, to) in [(A, B), (B, C)] {
        let trace = db.trace_memory(Some(p), None, Some(from)).await?;
        let links = trace["matches"][0]["superseded_by"].as_array().unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0]["to"]["source_id"], to);
    }
    let then = db
        .recall(
            p,
            Lens {
                known_by: NaiveDate::from_ymd_opt(2027, 1, 4),
                as_of: None,
            },
        )
        .await?;
    assert_eq!(then.answers[0].status, Status::Conflict);
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn forgetting_is_reversible_and_revocation_cuts_off_every_route_to_a_choice() -> Result<()> {
    let db = lab().await?;
    for (day, source, text) in [
        (2, A, "I chose ApplefieldDB as the database."),
        (3, B, MIDDLE),
        (4, C, FINAL),
    ] {
        db.capture(say(PROJECT, source, day, text)).await?;
    }
    db.drain().await?;
    let initial = db.recall(PROJECT, Lens::default()).await?;
    current_is_c(&initial.answers);
    for (from, to, date) in [(A, B, "2027-01-03"), (B, C, "2027-01-04")] {
        let trace = db.trace_memory(Some(PROJECT), None, Some(from)).await?;
        let row = single_match(&trace, from);
        let edges = row["superseded_by"].as_array().unwrap();
        assert_eq!(edges.len(), 1, "preserve direct links without skipping B");
        assert_eq!(edges[0]["key"], "database");
        assert_eq!(edges[0]["reason"], "change");
        assert_eq!(edges[0]["from"], json!({"source_id":from,"revision":1}));
        assert_eq!(edges[0]["to"], json!({"source_id":to,"revision":1}));
        assert_eq!(edges[0]["effective_on"], date);
    }

    assert!(db.forget(PROJECT, B).await?);
    let hidden = db.recall(PROJECT, Lens::default()).await?;
    current_is_c(&hidden.answers);
    let visible = serde_json::to_string(&hidden)?;
    assert!(!visible.contains(B) && !visible.contains("BeechfieldDB"));
    let trace = db
        .trace_memory(Some(PROJECT), Some("BeechfieldDB"), None)
        .await?;
    let middle = single_match(&trace, B);
    assert_eq!(middle["text"], MIDDLE);
    assert_eq!(middle["dormant"], true);
    assert_eq!(middle["superseded_by"][0]["to"]["source_id"], C);
    current_is_c(&serde_json::from_value::<Vec<Answer>>(
        middle["current"].clone(),
    )?);

    assert!(db.restore(PROJECT, B).await?);
    db.drain().await?;
    let restored = db.recall(PROJECT, Lens::default()).await?;
    assert_eq!(restored.evidence, initial.evidence);
    current_is_c(&restored.answers);
    assert!(db.forget(PROJECT, C).await?);
    let held = db.recall(PROJECT, Lens::default()).await?;
    assert!(
        !held
            .answers
            .iter()
            .any(|a| a.key == "database" && a.value.is_some())
    );
    assert!(held.summary.is_empty());
    let trace = db.trace_memory(Some(PROJECT), None, Some(C)).await?;
    let latest = single_match(&trace, C);
    assert_eq!(latest["dormant"], true);
    assert_eq!(latest["text"], FINAL);
    assert_eq!(latest["superseded_by"], json!([]));

    assert!(db.restore(PROJECT, C).await?);
    db.drain().await?;
    current_is_c(&db.recall(PROJECT, Lens::default()).await?.answers);
    assert!(db.revoke(PROJECT, C).await?);
    let rejected = db.restore(PROJECT, C).await.unwrap_err().to_string();
    assert!(!rejected.contains(C) && !rejected.contains("CloverfieldDB"));
    let by_id = db.trace_memory(Some(PROJECT), None, Some(C)).await?;
    let by_text = db.trace_memory(None, Some("CloverfieldDB"), None).await?;
    assert_eq!(by_id["matches"], json!([]));
    assert_eq!(by_text["matches"], json!([]));
    let predecessor = db.trace_memory(Some(PROJECT), None, Some(B)).await?;
    let ordinary = db.recall(PROJECT, Lens::default()).await?;
    let remaining = serde_json::to_string(&(ordinary, predecessor, by_id, by_text))?;
    assert!(!remaining.contains(C) && !remaining.contains("CloverfieldDB"));
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn a_parked_switch_blocks_the_old_plan_but_allows_a_new_choice() -> Result<()> {
    let db = lab().await?;
    let p = "interrupted-switch";
    db.capture(say(p, A, 1, "I chose ApplefieldDB as the database."))
        .await?;
    db.drain().await?;
    db.plan(p, "store", &["database".into()], &["prepare".into()])
        .await?;
    db.capture(say(p, B, 2, MIDDLE)).await?;
    db.capture(say(p, "unrelated", 3, "I chose Rust for this project."))
        .await?;
    assert!(db.process_one().await?);
    assert!(db.forget(p, B).await?);
    assert!(db.resume(p, "store").await?.next_step.is_none());
    assert!(db.complete(p, "store", "prepare").await.is_err());

    // The last queued item can leave without another worker ever running.
    assert!(db.revoke(p, "unrelated").await?);
    assert!(db.resume(p, "store").await?.next_step.is_none());
    db.capture(say(p, C, 4, "I chose BeechfieldDB as the database."))
        .await?;
    db.drain().await?;
    let current = db.resume(p, "store").await?;
    assert!(current.next_step.is_none());
    let choice = &current.current[0];
    assert_eq!(choice.status, Status::Confirmed);
    assert_eq!(choice.value.as_deref(), Some("BeechfieldDB"));
    assert_eq!(choice.citations.len(), 1);
    assert_eq!(choice.citations[0].source_id, C);

    let through = |day| Lens {
        known_by: NaiveDate::from_ymd_opt(2027, 1, day),
        as_of: None,
    };
    let first = db.recall(p, through(1)).await?;
    assert_eq!(first.answers[0].value.as_deref(), Some("ApplefieldDB"));
    let gap = db.recall(p, through(3)).await?;
    assert!(
        !gap.answers
            .iter()
            .any(|a| a.key == "database" && a.status == Status::Confirmed)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn a_hidden_handover_cannot_restore_the_previous_owners_authority() -> Result<()> {
    let db = lab().await?;
    let p = "reassigned-migration";
    for (day, id, text) in [
        (1, "promise", "I will migrate the app by January 9."),
        (2, "handover", "We reassigned the migration to Jesse."),
        (3, "done", "I completed the migration."),
        (4, "move", "I changed the deadline to January 10."),
    ] {
        let mut event = say(p, id, day, text);
        if id == "handover" {
            event.message.speaker = "Morgan".into();
        } else {
            event.message.role = Role::Participant;
        }
        db.capture(event).await?;
    }
    db.drain().await?;
    let before = db.recall(p, Lens::default()).await?;
    assert!(before.answers.iter().any(|a| a.key == "migration.owner"
        && a.status == Status::Confirmed
        && a.value.as_deref() == Some("Jesse")));
    assert!(db.forget(p, "handover").await?);
    let view = db.recall(p, Lens::default()).await?;
    for answer in view
        .answers
        .iter()
        .filter(|a| a.status == Status::Confirmed)
    {
        assert_ne!(answer.key, "migration.owner");
        assert_ne!(answer.key, "migration.status");
        assert_ne!(answer.value.as_deref(), Some("2027-01-10"));
    }
    Ok(())
}
