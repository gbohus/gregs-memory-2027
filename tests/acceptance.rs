//! Fictional, black-box checks of the local service. Run serially with scripts/lab test.
//! Concurrent tasks exercise the store. They do not measure unprompted use by a live agent.
use anyhow::Result;
use chrono::NaiveDate;
use greg_memory::{model::*, store::Store};
use std::sync::Arc;
use tokio::{sync::Barrier, task::JoinSet};

async fn lab() -> Result<Store> {
    assert!(
        std::env::var("GM_DATABASE")?.starts_with("gm27_test_"),
        "acceptance tests require a disposable database from scripts/lab test"
    );
    let store = Store::connect().await?;
    store.init().await?;
    Ok(store)
}

fn jan(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, day).unwrap()
}

fn as_of(day: u32) -> Lens {
    Lens {
        as_of: Some(jan(day)),
        ..Lens::default()
    }
}

fn known_by(day: u32) -> Lens {
    Lens {
        known_by: Some(jan(day)),
        ..Lens::default()
    }
}

fn lead(project: &str, source: &str, day: u32, text: &str) -> Capture {
    Capture {
        origin: None,
        request_id: format!("{project}-{source}"),
        message: Message {
            project: project.into(),
            source_id: source.into(),
            revision: 1,
            speaker: "Riley".into(),
            role: Role::Lead,
            text: text.into(),
            said_on: jan(day),
            learned_on: jan(day),
        },
    }
}

fn from(mut input: Capture, speaker: &str, role: Role) -> Capture {
    input.message.speaker = speaker.into();
    input.message.role = role;
    input
}

async fn drain(store: &Store) -> Result<()> {
    while store.process_one().await? {}
    Ok(())
}

async fn fresh(project: &str, lens: Lens) -> Result<Snapshot> {
    let result = Store::connect()
        .await?
        .recall(project, lens.clone())
        .await?;
    assert_eq!(result.project, project);
    assert_eq!(result.lens, lens);
    assert_eq!((result.pending, result.failed), (0, 0));
    assert!(
        result
            .evidence
            .iter()
            .all(|item| item.message.project == project)
    );
    Ok(result)
}

fn answer<'a>(snapshot: &'a Snapshot, key: &str) -> &'a Answer {
    let mut matches = snapshot.answers.iter().filter(|a| a.key == key);
    let result = matches
        .next()
        .unwrap_or_else(|| panic!("missing {key} in {snapshot:?}"));
    assert!(matches.next().is_none(), "multiple answers for {key}");
    assert!(!result.citations.is_empty(), "missing evidence for {key}");
    result
}

fn confirmed<'a>(snapshot: &'a Snapshot, key: &str, value: &str) -> &'a Answer {
    let result = answer(snapshot, key);
    assert_eq!(result.status, Status::Confirmed);
    assert_eq!(result.value.as_deref(), Some(value));
    result
}

fn engine_open(snapshot: &Snapshot) {
    let engine = answer(snapshot, "engine");
    assert_eq!(engine.status, Status::Open);
    assert_eq!(engine.value, None);
}

fn excludes(snapshot: &Snapshot, forbidden: &str) {
    // Include derived answers, reasons and citations in disclosure checks.
    assert!(
        !serde_json::to_string(snapshot).unwrap().contains(forbidden),
        "unexpected {forbidden} in {snapshot:?}"
    );
}

async fn race(store: &Store, inputs: Vec<Capture>) -> Result<Vec<String>> {
    let start = Arc::new(Barrier::new(inputs.len()));
    let mut writers = JoinSet::new();
    for input in inputs {
        let (store, start) = (store.clone(), Arc::clone(&start));
        writers.spawn(async move {
            start.wait().await;
            store.capture(input).await.map(|receipt| receipt.status)
        });
    }
    let mut statuses = vec![];
    while let Some(result) = writers.join_next().await {
        statuses.push(result??);
    }
    Ok(statuses)
}

// Only the source utterances go into the store. Assertions stay on the evaluator side.
const L1: &str = "Could we try Cedar for memory? I’m still comparing engines.";
const L2: &str = "I recommend Cedar.";
const L3: &str = "Today, January 3, I chose PostgreSQL as the database for Project Lantern. We haven’t chosen a memory engine.";

async fn opening(store: &Store, project: &str) -> Result<Capture> {
    let suggestion = from(lead(project, "L2", 2, L2), "Assistant", Role::Agent);
    store.capture(lead(project, "L1", 2, L1)).await?;
    store.capture(suggestion.clone()).await?;
    Ok(suggestion)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires scripts/lab test"]
async fn lantern_twenty_relays_still_count_as_one_recommendation() -> Result<()> {
    let store = lab().await?;
    let project = "lantern";
    let suggestion = opening(&store, project).await?;
    let copies = (0..20)
        .map(|n| Capture {
            origin: suggestion.origin.clone(),
            request_id: format!("relay-{n}"),
            message: suggestion.message.clone(),
        })
        .collect();
    assert_eq!(race(&store, copies).await?, vec!["duplicate"; 20]);
    drain(&store).await?;
    let before = fresh(project, Lens::default()).await?;
    engine_open(&before);
    assert_eq!(before.evidence.len(), 2);
    assert_eq!(
        before
            .evidence
            .iter()
            .filter(|e| e.message == suggestion.message)
            .count(),
        1
    );
    assert!(!before.answers.iter().any(|a| a.status == Status::Confirmed));

    store.capture(lead(project, "L3", 3, L3)).await?;
    let pending = store.recall(project, Lens::default()).await?;
    assert_eq!(pending.pending, 1);
    drain(&store).await?;

    let now = fresh(project, Lens::default()).await?;
    engine_open(&now);
    let decision = confirmed(&now, "database", "PostgreSQL");
    assert_eq!(decision.effective_on, Some(jan(3)));
    assert_eq!(decision.reason, None);
    assert_eq!(decision.citations.len(), 1);
    let source = &decision.citations[0];
    assert_eq!(source.source_id, "L3");
    assert_eq!(source.revision, 1);
    assert_eq!(source.speaker, "Riley");
    assert_eq!(source.kind, Kind::Decision);
    assert_eq!(source.said_on, jan(3));
    let past = fresh(project, as_of(2)).await?;
    assert_eq!(past.answers, before.answers);
    excludes(&past, "PostgreSQL");
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn changed_control_and_revocation_are_scoped_even_for_history() -> Result<()> {
    let store = lab().await?;
    for (project, name) in [
        ("lantern-00000001", "PostgreSQL"),
        ("lantern-00000002", "RiverDB"),
    ] {
        opening(&store, project).await?;
        store
            .capture(lead(project, "L3", 3, &L3.replace("PostgreSQL", name)))
            .await?;
    }
    drain(&store).await?;
    let before = fresh("lantern-00000001", Lens::default()).await?;
    confirmed(&before, "database", "PostgreSQL");
    excludes(&before, "RiverDB");
    assert!(store.revoke("lantern-00000001", "L3").await?);
    for lens in [Lens::default(), as_of(3), known_by(3)] {
        let restricted = fresh("lantern-00000001", lens.clone()).await?;
        excludes(&restricted, "PostgreSQL");
        excludes(&restricted, "L3");
        assert_eq!(restricted.evidence.len(), 2);
        engine_open(&restricted);
        let control = fresh("lantern-00000002", lens).await?;
        confirmed(&control, "database", "RiverDB");
        engine_open(&control);
        excludes(&control, "PostgreSQL");
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn late_report_distinguishes_effective_date_from_available_evidence() -> Result<()> {
    let store = lab().await?;
    let project = "lantern-00000003";
    opening(&store, project).await?;
    store
        .capture(lead(project, "L3", 4, &L3.replace("Today", "Yesterday")))
        .await?;
    drain(&store).await?;
    let then = fresh(project, known_by(3)).await?;
    engine_open(&then);
    excludes(&then, "PostgreSQL");
    let retrospective = fresh(project, as_of(3)).await?;
    let decision = confirmed(&retrospective, "database", "PostgreSQL");
    assert_eq!(decision.effective_on, Some(jan(3)));
    assert_eq!(decision.citations[0].said_on, jan(4));
    assert_eq!(decision.citations[0].learned_on, jan(4));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires scripts/lab test"]
async fn concurrent_retries_are_idempotent_and_collisions_preserve_original() -> Result<()> {
    let store = lab().await?;
    let input = lead("lantern-00000004", "origin", 3, L3);
    let statuses = race(&store, vec![input.clone(); 20]).await?;
    assert_eq!(statuses.iter().filter(|s| *s == "accepted").count(), 1);
    assert_eq!(statuses.iter().filter(|s| *s == "replayed").count(), 19);
    let receipt = store.capture(input.clone()).await?;
    assert_eq!(receipt.status, "replayed");
    assert_eq!(receipt.source_id, "origin");
    assert_eq!(receipt.revision, 1);

    let mut collision = input.clone();
    collision.message.text = L3.replace("PostgreSQL", "RiverDB");
    assert!(
        store.capture(collision.clone()).await.is_err(),
        "edited content replayed as an identical request"
    );
    collision.message.source_id = "another".into();
    assert!(
        store.capture(collision.clone()).await.is_err(),
        "request ID reused with different content"
    );
    collision.request_id = "different-request".into();
    collision.message.source_id = input.message.source_id.clone();
    assert!(
        store.capture(collision).await.is_err(),
        "source revision silently overwritten"
    );
    assert!(store.process_one().await?);
    assert!(!store.process_one().await?);
    let result = fresh("lantern-00000004", Lens::default()).await?;
    confirmed(&result, "database", "PostgreSQL");
    excludes(&result, "RiverDB");
    assert_eq!(result.evidence.len(), 1);
    assert_eq!(result.evidence[0].message, input.message);
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn late_revision_cannot_replace_newer_edit_or_reappear_after_revocation() -> Result<()> {
    let store = lab().await?;
    let project = "lantern-00000005";
    let edit = |revision: i32, day, value| {
        let mut capture = lead(project, "choice", 3, &L3.replace("PostgreSQL", value));
        capture.request_id = format!("edit-{revision}");
        capture.message.revision = revision;
        capture.message.learned_on = jan(day);
        capture
    };
    store.capture(edit(1, 3, "PineDB")).await?;
    drain(&store).await?;
    confirmed(
        &fresh(project, Lens::default()).await?,
        "database",
        "PineDB",
    );

    store.capture(edit(3, 5, "MapleDB")).await?;
    let pending = store.recall(project, Lens::default()).await?;
    assert_eq!(pending.pending, 1);
    drain(&store).await?;
    store.capture(edit(2, 6, "OakDB")).await?;
    drain(&store).await?;
    let current = fresh(project, Lens::default()).await?;
    let decision = confirmed(&current, "database", "MapleDB");
    assert_eq!(decision.citations[0].revision, 3);
    assert_eq!(current.evidence.len(), 1);
    let old = fresh(project, known_by(4)).await?;
    assert_eq!(
        confirmed(&old, "database", "PineDB").citations[0].revision,
        1
    );

    store.capture(edit(4, 7, "AshDB")).await?;
    assert!(store.revoke(project, "choice").await?);
    drain(&store).await?;
    for lens in [Lens::default(), known_by(4), known_by(6)] {
        let restricted = fresh(project, lens).await?;
        assert!(restricted.evidence.is_empty() && restricted.answers.is_empty());
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires scripts/lab test"]
async fn repeated_inferences_require_explicit_approval_for_a_standing_instruction() -> Result<()> {
    let store = lab().await?;
    let project = "preferences";
    let rule = "Use Rust by default for all new services.";
    let hints = (1..=20)
        .map(|day| lead(project, &format!("hint-{day}"), day, "I prefer Rust."))
        .collect();
    assert_eq!(race(&store, hints).await?, vec!["accepted"; 20]);
    store
        .capture(lead(
            project,
            "selection",
            21,
            "We chose Rust for this project.",
        ))
        .await?;
    store
        .capture(from(
            lead(project, "echo", 22, rule),
            "Assistant",
            Role::Agent,
        ))
        .await?;
    drain(&store).await?;
    let before = fresh(project, Lens::default()).await?;
    assert_eq!(before.evidence.len(), 22);
    confirmed(&before, "language", "Rust");
    assert_eq!(
        answer(&before, "default.language").status,
        Status::Suggested
    );

    store.capture(lead(project, "approval", 23, rule)).await?;
    drain(&store).await?;
    let after = fresh(project, Lens::default()).await?;
    assert_eq!(answer(&after, "default.language").status, Status::Suggested);
    let approved = confirmed(&after, "default.language.new_services", "Rust");
    assert_eq!(approved.citations.len(), 1);
    assert_eq!(approved.citations[0].source_id, "approval");
    assert!(store.revoke(project, "approval").await?);
    let again = fresh(project, known_by(23)).await?;
    assert_eq!(again.answers, before.answers);
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn a_direct_change_settles_only_the_named_default_and_preserves_its_history() -> Result<()> {
    use greg_memory::handoff::Review;
    let store = lab().await?;
    let project = "service-defaults";
    let key = "default.language.new_services";
    for (id, statement) in [
        ("project", "We chose Go for this project."),
        ("prior", "Use Python by default for new services."),
    ] {
        store.capture(lead(project, id, 1, statement)).await?;
    }
    drain(&store).await?;
    store
        .plan(project, "setup", &[key.into()], &["prepare".into()])
        .await?;
    store
        .capture(lead(
            project,
            "other",
            2,
            "Always use Java for new services.",
        ))
        .await?;
    let update = "From now on, make Rust the default language for new services.";
    store
        .capture(from(
            lead(project, "suggestion", 3, update),
            "Assistant",
            Role::Agent,
        ))
        .await?;
    drain(&store).await?;
    let unresolved = store.resume(project, "setup").await?;
    assert_eq!(unresolved.review[key], Review::Disputed);
    assert!(unresolved.decision_question.is_some());
    store
        .capture(lead(project, "instruction", 4, update))
        .await?;
    drain(&store).await?;
    let now = fresh(project, Lens::default()).await?;
    confirmed(&now, "language", "Go");
    let rule = confirmed(&now, key, "Rust");
    assert_eq!(rule.citations.len(), 1);
    assert_eq!(rule.citations[0].source_id, "instruction");
    let changed = store.resume(project, "setup").await?;
    assert_eq!(changed.review[key], Review::Changed);
    assert!(changed.decision_question.is_none() && changed.next_step.is_none());
    confirmed(&fresh(project, as_of(1)).await?, key, "Python");
    for earlier in ["prior", "other"] {
        let history = store
            .trace_memory(Some(project), None, Some(earlier))
            .await?;
        let link = &history["matches"][0]["superseded_by"][0];
        assert_eq!(link["to"]["source_id"], "instruction");
        assert_eq!(link["reason"], "resolution");
    }
    store.forget(project, "instruction").await?;
    let parked = fresh(project, Lens::default()).await?;
    assert!(
        !parked
            .answers
            .iter()
            .any(|a| a.key == key && a.status == Status::Confirmed)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn only_a_correction_changes_the_original_commitment() -> Result<()> {
    let store = lab().await?;
    let promise = "I’ll migrate the app by January 8 because the current design struggles with concurrent writes.";
    for (project, reply) in [
        ("correction", "I misspoke. I meant January 11 all along."),
        ("reschedule", "We moved the deadline to January 11 today."),
    ] {
        for (id, day, text) in [("promise", 4, promise), ("reply", 6, reply)] {
            store
                .capture(from(
                    lead(project, id, day, text),
                    "Brian",
                    Role::Participant,
                ))
                .await?;
        }
    }
    drain(&store).await?;
    for project in ["correction", "reschedule"] {
        let then = fresh(project, known_by(5)).await?;
        confirmed(&then, "migration.deadline", "2027-01-08");
        excludes(&then, "2027-01-11");
        let current = fresh(project, Lens::default()).await?;
        confirmed(&current, "migration.owner", "Brian");
        confirmed(&current, "migration.deadline", "2027-01-11");
        assert!(!current.answers.iter().any(|a| a.key == "migration.status"));
    }
    let corrected = fresh("correction", as_of(5)).await?;
    let deadline = confirmed(&corrected, "migration.deadline", "2027-01-11");
    assert_eq!(deadline.effective_on, Some(jan(4)));
    assert_eq!(
        deadline.reason.as_deref(),
        Some("the current design struggles with concurrent writes")
    );
    for src in ["reply", "promise"] {
        assert!(
            deadline
                .citations
                .iter()
                .any(|c| c.source_id == src && c.speaker == "Brian")
        );
    }
    let moved = fresh("reschedule", as_of(5)).await?;
    confirmed(&moved, "migration.deadline", "2027-01-08");

    // With the original withheld, the correction alone cannot supply its date or rationale.
    assert!(store.revoke("correction", "promise").await?);
    let limited = fresh("correction", as_of(5)).await?;
    excludes(&limited, "concurrent writes");
    assert!(
        !limited
            .answers
            .iter()
            .any(|a| a.status == Status::Confirmed)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn lead_dispute_preserves_both_sources_until_resolved() -> Result<()> {
    let store = lab().await?;
    let project = "handover";
    store
        .capture(lead(
            project,
            "plan",
            3,
            "Sarah owns the migration, due February 1.",
        ))
        .await?;
    store
        .capture(lead(
            project,
            "handover",
            4,
            "The migration is handed over to David.",
        ))
        .await?;
    store
        .capture(from(
            lead(project, "objection", 5, "Sarah still owns the migration."),
            "Alex",
            Role::Lead,
        ))
        .await?;
    drain(&store).await?;
    confirmed(&fresh(project, as_of(3)).await?, "migration.owner", "Sarah");
    confirmed(&fresh(project, as_of(4)).await?, "migration.owner", "David");
    let dispute = fresh(project, Lens::default()).await?;
    let owner = answer(&dispute, "migration.owner");
    assert_eq!(owner.status, Status::Conflict);
    assert_eq!(owner.value, None);
    for id in ["handover", "objection"] {
        assert!(owner.citations.iter().any(|c| c.source_id == id));
    }
    confirmed(&dispute, "migration.deadline", "2027-02-01");
    store
        .capture(lead(
            project,
            "resolution",
            6,
            "I confirm David owns the migration. We moved the deadline to February 12.",
        ))
        .await?;
    drain(&store).await?;
    let resolution = fresh(project, Lens::default()).await?;
    confirmed(&resolution, "migration.owner", "David");
    confirmed(&resolution, "migration.deadline", "2027-02-12");
    assert_eq!(fresh(project, as_of(5)).await?.answers, dispute.answers);
    Ok(())
}
