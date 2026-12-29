//! Data boundaries and time travel for the synthetic Codex intake.
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use greg_memory::{
    intake::{Action, Session},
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
    let mut v = json!({"session_id":s.id, "turn_id":turn,"cwd":if s.projectless{"/demo/Personal"}else{"/demo/Atlas"}});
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

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn withdrawn_prompt_cannot_be_read_through_an_existing_or_late_reply() -> Result<()> {
    let (db, s) = setup("sim-withdraw", "fiction-withdraw").await?;
    for (turn, late) in [("first", false), ("second", true)] {
        let p = hook(&s, turn, CHOICE, false);
        let a = hook(&s, turn, REPLY, true);
        s.apply(&db, Action::Hook(&p, time(3))).await?;
        if !late {
            s.apply(&db, Action::Hook(&a, time(3))).await?;
        }
        db.drain().await?;
        let view = db.recall(s.project, Lens::default()).await?;
        let prompt = view
            .evidence
            .iter()
            .find(|e| e.message.text == CHOICE)
            .unwrap();
        assert_eq!(prompt.origin.turn_id.as_deref(), Some(turn));
        assert!(db.revoke(s.project, &prompt.message.source_id).await?);
        s.apply(&db, Action::Hook(&a, time(4))).await?;
        s.apply(&db, Action::Hook(&p, time(4))).await?;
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
    let msg = CHOICE.to_owned() + " We haven’t chosen a memory engine.";
    s.apply(&db, Action::Hook(&hook(&s, "turn-2", &msg, false), time(4)))
        .await?;
    db.drain().await?;
    let initial = db.recall(s.project, known(4)).await?;
    let original = &initial.evidence[0];
    assert_eq!(original.message.said_on, time(4).date_naive());
    assert!(original.origin.sent_at.is_none());
    let all = baseline(&s);
    s.apply(&db, Action::Sync(all.as_bytes(), time(6))).await?;
    assert_eq!(db.recall(s.project, known(4)).await?, initial);
    db.drain().await?;
    let revised = db.recall(s.project, Lens::default()).await?;
    assert_eq!(revised.evidence.len(), 3);
    let changed = revised
        .evidence
        .iter()
        .find(|e| e.origin.message_id == "msg_u02")
        .unwrap();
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
    assert!(!serde_json::to_string(&db.recall(s.project, known(4)).await?)?.contains("FernDB"));
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn projectless_sessions_do_not_borrow_a_named_projects_scope() -> Result<()> {
    let (db, mut personal) = setup("sim-private", "fiction-personal").await?;
    personal.projectless = true;
    let p = hook(&personal, "t", "We chose Rust for this project.", false);
    personal.apply(&db, Action::Hook(&p, time(3))).await?;
    for other in [
        Session {
            project: personal.project,
            id: "fiction-other",
            projectless: false,
        },
        Session {
            project: personal.project,
            id: "fiction-personal2",
            projectless: true,
        },
        Session {
            project: "sim-other",
            id: personal.id,
            projectless: true,
        },
    ] {
        assert!(
            other
                .apply(
                    &db,
                    Action::Hook(&hook(&other, "t", CHOICE, false), time(3))
                )
                .await
                .is_err()
        );
    }
    db.drain().await?;
    let view = db.recall(personal.project, Lens::default()).await?;
    assert_eq!(view.evidence.len(), 1);
    let e = &view.evidence[0];
    assert!(e.origin.project_id.is_none() && e.origin.project.is_none());
    assert_eq!(e.origin.conversation_id, personal.id);
    assert_eq!(e.origin.turn_id.as_deref(), Some("t"));
    assert!(!serde_json::to_string(&view)?.contains("Atlas"));
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn conflicting_delivery_holds_the_plan_until_the_original_is_checked() -> Result<()> {
    let (db, s) = setup("sim-disagreement", "fiction-disagreement").await?;
    let text = CHOICE.to_owned() + " We haven’t chosen a memory engine.";
    s.apply(
        &db,
        Action::Hook(&hook(&s, "turn-2", &text, false), time(3)),
    )
    .await?;
    db.drain().await?;
    db.plan(
        s.project,
        "transfer",
        &["database".into()],
        &["index".into()],
    )
    .await?;
    let alternate = baseline(&s).replace("FernDB", "MapleDB");
    assert!(
        s.apply(&db, Action::Sync(alternate.as_bytes(), time(4)))
            .await
            .is_err()
    );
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
    let matched = baseline(&s);
    let state = s
        .apply(&db, Action::Sync(matched.as_bytes(), time(5)))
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
async fn exclusions_cover_replies_and_replays_before_storage() -> Result<()> {
    let (db, s) = setup("sim-no-content", "fiction-no-content").await?;
    let sensitive = "Fake password: only-for-the-fictional-test and the database is CobaltDB.";
    let echo = "You said CobaltDB.";
    let p = hook(&s, "turn-1", sensitive, false);
    let r = hook(&s, "turn-1", echo, true);
    for raw in [&p, &r] {
        let receipt = s.apply(&db, Action::Hook(raw, time(2))).await?;
        assert!(!serde_json::to_string(&receipt)?.contains("Cobalt"));
        assert_eq!(receipt.stored, 0);
    }
    let snap = baseline(&s)
        .replace(
            "Could we try Cedar for memory? I’m still comparing engines.",
            sensitive,
        )
        .replace("I recommend Cedar.", echo);
    let status = s.apply(&db, Action::Sync(snap.as_bytes(), time(4))).await?;
    assert_eq!((status.filtered, status.stored), (2, 1));
    db.drain().await?;
    let v = db.recall(s.project, Lens::default()).await?;
    assert!(v.excluded);
    assert_eq!(v.evidence.len(), 1);
    assert_eq!(v.evidence[0].origin.message_id, "msg_u02");
    assert!(!serde_json::to_string(&v)?.contains("Cobalt"));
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

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn an_attachment_cannot_become_a_text_only_choice_in_either_delivery_order() -> Result<()> {
    for (project, id, hook_first) in [
        ("sim-image-first", "fiction-image-first", false),
        ("sim-image-last", "fiction-image-last", true),
    ] {
        let (db, s) = setup(project, id).await?;
        let prompt = hook(&s, "turn-2", CHOICE, false);
        let answer = hook(&s, "turn-2", REPLY, true);
        let mut rows: Vec<serde_json::Value> = baseline(&s)
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
        let msg = &mut rows[3]["payload"];
        msg["content"] = json!([{"type":"input_text","text":CHOICE},{"type":"input_image"}]);
        msg["internal_chat_message_metadata_passthrough"]["content_item_kinds"] =
            json!(["text", "image"]);
        let snapshot: String = rows.iter().map(|r| format!("{r}\n")).collect();
        if hook_first {
            for raw in [&prompt, &answer] {
                s.apply(&db, Action::Hook(raw, time(3))).await?;
            }
            db.drain().await?;
        }
        s.apply(&db, Action::Sync(snapshot.as_bytes(), time(4)))
            .await?;
        for raw in [&prompt, &answer] {
            s.apply(&db, Action::Hook(raw, time(5))).await?;
        }
        let status = s
            .apply(&db, Action::Sync(snapshot.as_bytes(), time(6)))
            .await?;
        assert_eq!(status.stored, 2);
        db.drain().await?;
        for lens in [Lens::default(), known(3)] {
            let view = db.recall(project, lens).await?;
            assert!(!serde_json::to_string(&view)?.contains("FernDB"));
        }
    }
    Ok(())
}
