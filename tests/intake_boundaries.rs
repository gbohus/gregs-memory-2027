//! Data boundaries and time travel for the synthetic Codex intake.
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use greg_memory::{
    intake::{Action, MAX_EVENT, Session},
    model::{Lens, Status},
    store::Store,
};
use serde_json::json;

const CHOICE: &str = "I chose FernDB as the database for Project Atlas.";
const REPLY: &str = "You chose FernDB.";
const BASE: &str = include_str!("fixtures/codex-lab/baseline.jsonl");

fn time(day: u32) -> DateTime<Utc> {
    format!("2027-01-{day:02}T12:00:00Z").parse().unwrap()
}
fn known(day: u32) -> Lens {
    Lens {
        known_by: Some(time(day).date_naive()),
        as_of: None,
    }
}
async fn setup(project: &'static str, id: &'static str) -> Result<(Store, Session<'static>)> {
    ensure!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    Ok((
        db,
        Session {
            project,
            id,
            projectless: false,
        },
    ))
}

fn hook(s: &Session<'_>, turn: &str, text: &str, reply: bool) -> Vec<u8> {
    let mut v = json!({"session_id":s.id, "turn_id":turn,"cwd":"/demo/Atlas"});
    if reply {
        v["hook_event_name"] = json!("Stop");
        v["last_assistant_message"] = json!(text);
        v["stop_hook_active"] = json!(false);
    } else {
        v["hook_event_name"] = json!("UserPromptSubmit");
        v["prompt"] = json!(text);
    }
    serde_json::to_vec(&v).unwrap()
}
fn baseline(s: &Session<'_>) -> String {
    BASE.replace("fiction-101", s.id)
}
fn with_first_turn(s: &Session<'_>, prompt: &str, reply: &str) -> String {
    baseline(s)
        .replace(
            "Could we try Cedar for memory? I’m still comparing engines.",
            prompt,
        )
        .replace("I recommend Cedar.", reply)
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn a_large_tool_result_cannot_hide_the_next_decision_or_admit_oversized_dialogue()
-> Result<()> {
    let (db, s) = setup("sim-large-log", "fiction-large-log").await?;
    let all = with_first_turn(&s, "I chose CobaltDB as the database.", "CobaltDB it is.");
    let mut lines = all.lines();
    let header = lines.next().unwrap();
    // Even short text must stay out when the entire original exceeds the limit.
    let prompt = format!("{}{}", " ".repeat(MAX_EVENT), lines.next().unwrap());
    let reply = lines.next().unwrap();
    let decision = lines.next().unwrap();
    let log = json!({"type":"response_item", "payload":{"type":"function_call_output",
        "output":format!("I chose QuartzDB as the database.{}", "x".repeat(MAX_EVENT))}});
    let prefix = format!("{header}\n{prompt}\n{reply}\n{log}");
    let malformed = format!("{prefix}!\n{decision}\n");
    assert!(
        s.apply(&db, Action::Follow(malformed.as_bytes(), time(4)))
            .await
            .is_err()
    );
    assert!(
        db.recall(s.project, Lens::default())
            .await?
            .awaiting_transcript
    );
    let snapshot = format!("{prefix}\n{decision}\n");
    let status = s
        .apply(&db, Action::Follow(snapshot.as_bytes(), time(4)))
        .await?;
    assert_eq!((status.filtered, status.stored), (2, 1));
    db.drain().await?;
    let view = db.recall(s.project, Lens::default()).await?;
    assert!(view.excluded && !view.awaiting_transcript);
    assert_eq!(view.evidence.len(), 1);
    assert_eq!(view.evidence[0].origin.message_id, "msg_u02");
    assert!(view.answers.iter().any(|a| a.key == "database"
        && a.value.as_deref() == Some("FernDB")
        && a.status == Status::Confirmed));
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn withdrawn_prompt_cannot_be_read_through_an_existing_or_late_reply() -> Result<()> {
    for (project, id, late) in [
        ("sim-withdraw", "fiction-withdraw", false),
        ("sim-late-withdraw", "fiction-late-withdraw", true),
    ] {
        let (db, s) = setup(project, id).await?;
        let snapshot = with_first_turn(&s, CHOICE, REPLY);
        let mut lines = snapshot.split_inclusive('\n');
        let prompt_only: String = lines.by_ref().take(2).collect();
        let full = format!("{prompt_only}{}", lines.next().unwrap());
        let initial = if late { &prompt_only } else { &full };
        s.apply(&db, Action::Sync(initial.as_bytes(), time(3)))
            .await?;
        db.drain().await?;
        let view = db.recall(s.project, Lens::default()).await?;
        assert_eq!(view.evidence.iter().any(|e| e.message.text == REPLY), !late);
        let prompt = view
            .evidence
            .iter()
            .find(|e| e.message.text == CHOICE)
            .unwrap();
        assert_eq!(prompt.origin.turn_id.as_deref(), Some("turn-1"));
        assert!(db.revoke(s.project, &prompt.message.source_id).await?);
        assert!(
            db.restore(s.project, &prompt.message.source_id)
                .await
                .is_err()
        );
        let a = hook(&s, "turn-1", REPLY, true);
        s.apply(&db, Action::Signal(&a, time(4))).await?;
        let state = s
            .apply(&db, Action::Follow(full.as_bytes(), time(4)))
            .await?;
        assert_eq!(state.filtered, i64::from(late));
        db.drain().await?;
        for lens in [Lens::default(), known(3)] {
            let after = db.recall(s.project, lens).await?;
            assert!(
                after.answers.is_empty() && after.evidence.is_empty() && after.summary.is_empty()
            );
            assert!(!serde_json::to_string(&after)?.contains("FernDB"));
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn a_late_native_timestamp_cannot_rewrite_what_we_knew() -> Result<()> {
    let (db, s) = setup("sim-date", "fiction-date").await?;
    let all = baseline(&s);
    let dated = all.lines().next_back().unwrap();
    let mut undated: serde_json::Value = serde_json::from_str(dated)?;
    undated.as_object_mut().unwrap().remove("timestamp");
    undated["payload"].as_object_mut().unwrap().remove("id");
    let initial_text = format!("{}\n{undated}\n", all.lines().next().unwrap());
    s.apply(&db, Action::Sync(initial_text.as_bytes(), time(4)))
        .await?;
    db.drain().await?;
    let initial = db.recall(s.project, known(4)).await?;
    let original = &initial.evidence[0];
    assert_eq!(original.message.said_on, time(4).date_naive());
    assert!(original.origin.sent_at.is_none());
    let updated = format!("{initial_text}{dated}\n");
    s.apply(&db, Action::Follow(updated.as_bytes(), time(6)))
        .await?;
    assert_eq!(db.recall(s.project, known(4)).await?, initial);
    db.drain().await?;
    let revised = db.recall(s.project, Lens::default()).await?;
    assert_eq!(revised.evidence.len(), 1);
    let changed = &revised.evidence[0];
    assert_eq!(changed.origin.message_id, "msg_u02");
    assert_eq!(changed.message.source_id, original.message.source_id);
    assert_eq!(changed.message.revision, 2);
    assert_eq!(changed.message.said_on, time(3).date_naive());
    assert_eq!(changed.message.learned_on, time(6).date_naive());
    assert_eq!(
        changed.origin.sent_at.unwrap().date_naive(),
        time(3).date_naive()
    );
    let decision = revised
        .answers
        .iter()
        .find(|a| a.key == "database")
        .unwrap();
    assert_eq!(decision.value.as_deref(), Some("FernDB"));
    assert_eq!(decision.citations.len(), 1);
    assert_eq!(db.recall(s.project, known(4)).await?, initial);
    s.apply(&db, Action::Forget(&changed.message.source_id))
        .await?;
    db.init().await?;
    s.apply(&db, Action::Sync(updated.as_bytes(), time(7)))
        .await?;
    for lens in [known(4), known(6), Lens::default()] {
        assert!(!serde_json::to_string(&db.recall(s.project, lens).await?)?.contains("FernDB"));
    }
    assert!(db.restore(s.project, &changed.message.source_id).await?);
    assert_eq!(db.recall(s.project, known(4)).await?, initial);
    assert_eq!(db.recall(s.project, Lens::default()).await?, revised);
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn conflicting_delivery_holds_the_plan_until_the_original_is_checked() -> Result<()> {
    let (db, s) = setup("sim-disagreement", "fiction-disagreement").await?;
    let original = baseline(&s);
    s.apply(&db, Action::Sync(original.as_bytes(), time(3)))
        .await?;
    db.drain().await?;
    db.plan(
        s.project,
        "transfer",
        &["database".into()],
        &["index".into()],
    )
    .await?;
    // Keep the verified prefix intact. Dispute the same native message in the suffix.
    let disputed = original
        .lines()
        .next_back()
        .unwrap()
        .replace("FernDB", "MapleDB");
    let alternate = format!("{original}{disputed}\n");
    // Parking should neither discard the conflicting delivery nor make it
    // affect unrelated work. Restoration must respect the unresolved conflict.
    let id = db
        .recall(s.project, Lens::default())
        .await?
        .answers
        .into_iter()
        .find(|a| a.key == "database")
        .unwrap()
        .citations[0]
        .source_id
        .clone();
    db.forget(s.project, &id).await?;
    assert!(
        s.apply(&db, Action::Sync(alternate.as_bytes(), time(4)))
            .await
            .is_err()
    );
    let state = s.apply(&db, Action::Status).await?;
    assert_eq!((state.offset, state.conflicts), (original.len(), 1));
    let parked = db.recall(s.project, Lens::default()).await?;
    assert!(!parked.awaiting_transcript && !serde_json::to_string(&parked)?.contains("FernDB"));
    db.restore(s.project, &id).await?;
    let view = db.recall(s.project, Lens::default()).await?;
    assert!(view.awaiting_transcript && view.summary.is_empty() && view.answers.is_empty());
    assert!(!serde_json::to_string(&view)?.contains("MapleDB"));
    assert!(db.resume(s.project, "transfer").await?.next_step.is_none());
    assert!(db.complete(s.project, "transfer", "index").await.is_err());
    assert_eq!(
        db.recall(s.project, known(3))
            .await?
            .answers
            .iter()
            .find(|a| a.key == "database")
            .unwrap()
            .status,
        Status::Confirmed
    );
    let state = s
        .apply(&db, Action::Sync(original.as_bytes(), time(5)))
        .await?;
    assert_eq!((state.stored, state.conflicts), (3, 0));
    db.drain().await?;
    assert_eq!(
        db.resume(s.project, "transfer").await?.next_step.as_deref(),
        Some("index")
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn dormant_turns_accept_provenance_but_never_a_conflicting_replay() -> Result<()> {
    let (db, s) = setup("sim-parked", "fiction-parked").await?;
    let all = with_first_turn(&s, "We chose Rust for this project.", "Rust it is.");
    let mut lines = all.split_inclusive('\n');
    let header = lines.next().unwrap();
    let prompt = lines.next().unwrap();
    let reply = lines.next().unwrap();
    let mut initial = header.to_string();
    for raw in [prompt, reply] {
        let mut item: serde_json::Value = serde_json::from_str(raw)?;
        item.as_object_mut().unwrap().remove("timestamp");
        item["payload"].as_object_mut().unwrap().remove("id");
        initial.push_str(&format!("{item}\n"));
    }
    initial.push_str(lines.next().unwrap());
    s.apply(&db, Action::Sync(initial.as_bytes(), time(4)))
        .await?;
    db.drain().await?;
    let before = db.recall(s.project, known(4)).await?;
    let source = &before
        .evidence
        .iter()
        .find(|e| e.message.text == "Rust it is.")
        .unwrap()
        .message
        .source_id;
    db.forget(s.project, source).await?;
    let parked = db.recall(s.project, Lens::default()).await?;
    assert_eq!(parked.evidence.len(), 1);
    // The native transcript supplies IDs and dates for both parked originals.
    let verified = format!("{initial}{prompt}{reply}");
    s.apply(&db, Action::Follow(verified.as_bytes(), time(5)))
        .await?;
    db.drain().await?;
    assert_eq!(db.recall(s.project, Lens::default()).await?, parked);
    for pair in [
        format!("{}{reply}", prompt.replace("Rust", "Swift")),
        format!("{prompt}{}", reply.replace("Rust", "Swift")),
    ] {
        let bad = format!("{verified}{pair}");
        let err = s
            .apply(&db, Action::Follow(bad.as_bytes(), time(6)))
            .await
            .unwrap_err();
        assert!(!err.to_string().contains("Swift"));
        let status = s.apply(&db, Action::Status).await?;
        assert_eq!((status.offset, status.conflicts), (verified.len(), 1));
        assert_eq!(db.recall(s.project, Lens::default()).await?, parked);
        // Restoring visibility cannot turn disputed text into an instruction.
        assert!(db.restore(s.project, source).await?);
        let held = db.recall(s.project, Lens::default()).await?;
        assert!(held.awaiting_transcript && held.answers.is_empty());
        assert!(!serde_json::to_string(&held)?.contains("Swift"));
        let cleared = s
            .apply(&db, Action::Sync(verified.as_bytes(), time(7)))
            .await?;
        assert_eq!(cleared.conflicts, 0);
        assert_eq!(db.recall(s.project, known(4)).await?, before);
        let current = db.recall(s.project, Lens::default()).await?;
        for native in ["msg_u01", "msg_a01"] {
            let part = current
                .evidence
                .iter()
                .find(|e| e.origin.message_id == native)
                .unwrap();
            assert_eq!(part.message.revision, 2);
            assert_eq!(part.message.said_on, time(2).date_naive());
        }
        db.forget(s.project, source).await?;
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn exclusions_cover_replies_and_replays_in_either_delivery_order() -> Result<()> {
    for (project, id, attachment, hook_first) in [
        ("sim-no-content", "fiction-no-content", false, true),
        ("sim-image-first", "fiction-image-first", true, false),
        ("sim-image-last", "fiction-image-last", true, true),
    ] {
        let (db, s) = setup(project, id).await?;
        let text = if attachment {
            "I chose CobaltDB as the database for Project Atlas."
        } else {
            "Fake password: only-for-the-fictional-test and the database is CobaltDB."
        };
        let echo = "You said CobaltDB.";
        let signals = [
            hook(&s, "turn-1", text, false),
            hook(&s, "turn-1", echo, true),
        ];
        let mut snapshot = with_first_turn(&s, text, echo);
        if attachment {
            let mut rows: Vec<serde_json::Value> = snapshot
                .lines()
                .map(serde_json::from_str)
                .collect::<Result<_, _>>()?;
            let msg = &mut rows[1]["payload"];
            msg["content"] = json!([{"type":"input_text","text":text},{"type":"input_image"}]);
            msg["internal_chat_message_metadata_passthrough"]["content_item_kinds"] =
                json!(["text", "image"]);
            snapshot = rows.iter().map(|r| format!("{r}\n")).collect();
        }
        if hook_first {
            for raw in &signals {
                let receipt = s.apply(&db, Action::Hook(raw, time(2))).await?;
                assert!(!serde_json::to_string(&receipt)?.contains("Cobalt"));
                assert_eq!(receipt.stored, 0);
            }
        }
        s.apply(&db, Action::Sync(snapshot.as_bytes(), time(4)))
            .await?;
        for raw in &signals {
            s.apply(&db, Action::Signal(raw, time(5))).await?;
        }
        let status = s
            .apply(&db, Action::Follow(snapshot.as_bytes(), time(6)))
            .await?;
        assert_eq!((status.filtered, status.stored, status.missing), (2, 1, 0));
        db.drain().await?;
        let view = db.recall(s.project, Lens::default()).await?;
        assert!(view.excluded && !view.awaiting_transcript);
        assert_eq!(view.evidence.len(), 1);
        assert_eq!(view.evidence[0].origin.message_id, "msg_u02");
        assert!(!serde_json::to_string(&view)?.contains("Cobalt"));
        assert!(!serde_json::to_string(&db.recall(project, known(3)).await?)?.contains("Cobalt"));
        assert!(
            db.plan(
                s.project,
                "absence",
                &["blocker".into()],
                &["prepare".into()]
            )
            .await
            .is_err()
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn unseen_change_after_pause_withholds_old_answer_until_recovery() -> Result<()> {
    let (db, s) = setup("sim-gap", "fiction-gap").await?;
    let all = baseline(&s);
    let prior = all.replacen(CHOICE, "I chose PineDB as the database.", 1);
    s.apply(&db, Action::Sync(prior.as_bytes(), time(3)))
        .await?;
    db.drain().await?;
    db.plan(s.project, "T1", &["database".into()], &["check".into()])
        .await?;
    s.apply(&db, Action::Pause).await?;
    let incomplete = format!("{prior}{{");
    assert!(
        s.apply(&db, Action::Resume(incomplete.as_bytes(), time(4)))
            .await
            .is_err()
    );
    assert!(s.apply(&db, Action::Status).await?.paused);
    s.apply(&db, Action::Resume(prior.as_bytes(), time(4)))
        .await?;
    let text = "We changed the database to BirchDB.";
    s.apply(&db, Action::Hook(&hook(&s, "turn-3", text, false), time(5)))
        .await?;
    let gap = db.recall(s.project, Lens::default()).await?;
    assert!(gap.awaiting_transcript && gap.answers.is_empty() && gap.summary.is_empty());
    assert!(db.resume(s.project, "T1").await?.next_step.is_none());
    assert!(db.complete(s.project, "T1", "check").await.is_err());
    let restored = format!(
        "{prior}{}\n",
        json!({"timestamp":time(5),"type":"response_item",
        "payload":{"type":"message","role":"user","id":"msg_u03","content":[{"type":"input_text","text":text}],
            "internal_chat_message_metadata_passthrough":{"turn_id":"turn-3","content_item_kinds":["text"]}}})
    );
    s.apply(&db, Action::Sync(restored.as_bytes(), time(5)))
        .await?;
    db.drain().await?;
    let v = db.recall(s.project, Lens::default()).await?;
    assert!(!v.awaiting_transcript);
    assert!(
        v.answers
            .iter()
            .any(|a| a.key == "database" && a.value.as_deref() == Some("BirchDB"))
    );
    assert!(db.resume(s.project, "T1").await?.next_step.is_none());
    Ok(())
}
