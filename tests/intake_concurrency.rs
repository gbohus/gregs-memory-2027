//! Simulated Codex deliveries to one session, using independent transactions.
use anyhow::{Result, ensure};
use chrono::{DateTime, Utc};
use greg_memory::{
    intake::{Action, Session},
    model::{Lens, Status},
    store::Store,
};
use serde_json::json;
use std::sync::Arc;
use tokio::{sync::Barrier, task::JoinSet};

const AT: &str = "2027-01-03T10:00:00Z";
const CHOICE: &str = "I chose FernDB as the database.";
const OTHER: &str = "I chose LakeDB as the database.";

async fn setup(project: &'static str, id: &'static str) -> Result<(Store, Arc<Session<'static>>)> {
    ensure!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    Ok((
        db,
        Arc::new(Session {
            project,
            id,
            projectless: false,
        }),
    ))
}

fn at() -> DateTime<Utc> {
    AT.parse().unwrap()
}

fn hook(session: &Session<'_>, text: &str) -> Vec<u8> {
    json!({"session_id": session.id, "cwd": "/demo/Atlas", "hook_event_name": "UserPromptSubmit",
           "turn_id": "one", "prompt": text})
    .to_string()
    .into_bytes()
}

fn prompt(turn: &str, text: &str) -> String {
    let row = json!({"timestamp": AT, "type":"response_item", "payload":{
        "type":"message", "role":"user", "id":format!("user-{turn}"),
        "content":[{"type":"input_text", "text":text}],
        "internal_chat_message_metadata_passthrough":{"turn_id":turn,"content_item_kinds":["text"]}
    }});
    format!("{row}\n")
}

fn snapshot(session: &Session<'_>, text: &str) -> String {
    let header = json!({"type":"session_meta","payload":{
        "id":session.id,"cwd":"/demo/Atlas","thread_source":"user","originator":"Codex Desktop"
    }});
    format!("{header}\n{}", prompt("one", text))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires scripts/lab test"]
async fn twenty_mixed_deliveries_converge_on_one_original() -> Result<()> {
    let (db, s) = setup("sim-mixed", "fiction-mixed").await?;
    let barrier = Arc::new(Barrier::new(20));
    let mut writers = JoinSet::new();
    for index in 0..20 {
        let (db, s, barrier) = (db.clone(), s.clone(), barrier.clone());
        writers.spawn(async move {
            // Hook text is untrusted, even if it arrives before every snapshot.
            let live = hook(&s, OTHER);
            let file = snapshot(&s, CHOICE);
            let signal = index % 2 == 0;
            let action = if signal {
                Action::Hook(&live, at())
            } else {
                Action::Sync(file.as_bytes(), at())
            };
            barrier.wait().await;
            s.apply(&db, action).await.map(|state| (signal, state))
        });
    }
    let mut acknowledged = 0;
    while let Some(result) = writers.join_next().await {
        let (signal, state) = result??;
        if signal && state.stored == 0 {
            assert_eq!((state.missing, state.offset), (1, 0));
        } else {
            assert_eq!((state.stored, state.missing), (1, 0));
        }
        acknowledged += 1;
    }
    assert_eq!(acknowledged, 20);
    assert_eq!(
        s.apply(&db, Action::Status).await?.offset,
        snapshot(&s, CHOICE).len()
    );
    db.drain().await?;
    let result = db.recall(s.project, Lens::default()).await?;
    assert_eq!(result.evidence.len(), 1);
    let original = &result.evidence[0];
    assert_eq!(original.origin.message_id, "user-one");
    assert_eq!(original.origin.sent_at, Some(at()));
    assert_eq!(original.message.text, CHOICE);
    let answer = result.answers.iter().find(|a| a.key == "database").unwrap();
    assert_eq!(answer.status, Status::Confirmed);
    assert_eq!(answer.value.as_deref(), Some("FernDB"));
    assert_eq!(answer.citations.len(), 1);
    assert_eq!(answer.citations[0].source_id, original.message.source_id);
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn misleading_signal_text_before_and_after_admission_has_no_authority() -> Result<()> {
    let (db, s) = setup("sim-conflict", "fiction-conflict").await?;
    let altered = hook(&s, OTHER);
    let pending = s.apply(&db, Action::Hook(&altered, at())).await?;
    assert_eq!((pending.stored, pending.missing), (0, 1));
    db.drain().await?;
    let waiting = db.recall(s.project, Lens::default()).await?;
    assert!(waiting.awaiting_transcript && waiting.evidence.is_empty());
    let file = snapshot(&s, CHOICE);
    s.apply(&db, Action::Sync(file.as_bytes(), at())).await?;
    db.drain().await?;
    let before = db.recall(s.project, Lens::default()).await?;
    assert_eq!(before.evidence.len(), 1);
    assert_eq!(before.evidence[0].message.text, CHOICE);
    let state = s.apply(&db, Action::Signal(&altered, at())).await?;
    assert_eq!(
        (state.stored, state.offset, state.conflicts),
        (1, file.len(), 0)
    );
    db.drain().await?;
    assert_eq!(db.recall(s.project, Lens::default()).await?, before);
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn invalid_snapshots_leave_both_the_cursor_and_the_evidence_unchanged() -> Result<()> {
    let (db, s) = setup("sim-rewind", "fiction-rewind").await?;
    let first = snapshot(&s, CHOICE);
    s.apply(&db, Action::Sync(first.as_bytes(), at())).await?;
    db.drain().await?;
    let before = db.recall(s.project, Lens::default()).await?;
    let next = first.clone() + &prompt("two", "We chose Rust for this project.");
    let rewritten = first.replace("FernDB", "LakeDB");
    assert_eq!(rewritten.len(), first.len());
    // The last case delivers one complete new prompt before an invalid line.
    // Retrying must not discover a partial commit from the rejected batch.
    for bad in [
        rewritten,
        first[..first.len() - 1].to_string(),
        format!("{next}{{bad json}}\n"),
    ] {
        assert!(
            s.apply(&db, Action::Sync(bad.as_bytes(), at()))
                .await
                .is_err()
        );
        let state = s.apply(&db, Action::Status).await?;
        assert_eq!(
            (state.stored, state.offset, state.partial),
            (1, first.len(), false)
        );
        db.drain().await?;
        assert_eq!(db.recall(s.project, Lens::default()).await?, before);
    }
    let state = s.apply(&db, Action::Sync(next.as_bytes(), at())).await?;
    assert_eq!((state.stored, state.offset), (2, next.len()));
    db.drain().await?;
    let view = db.recall(s.project, Lens::default()).await?;
    assert_eq!(view.evidence.len(), 2);
    assert!(
        view.answers
            .iter()
            .any(|a| a.key == "language" && a.value.as_deref() == Some("Rust"))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires scripts/lab test"]
async fn forgetting_a_turn_wins_against_simultaneous_and_late_replay() -> Result<()> {
    let (db, s) = setup("sim-forget-race", "fiction-forget-race").await?;
    let reply = "FernDB was chosen.";
    let live = hook(&s, CHOICE);
    let stop = json!({"session_id":s.id,"cwd":"/demo/Atlas","hook_event_name":"Stop",
        "turn_id":"one","last_assistant_message":reply,"stop_hook_active":false})
    .to_string();
    s.apply(&db, Action::Hook(&live, at())).await?;
    s.apply(&db, Action::Hook(stop.as_bytes(), at())).await?;
    let response = json!({"timestamp":AT, "type":"response_item","payload":{
        "type":"message","role":"assistant","phase":"final_answer","id":"answer-one",
        "content":[{"type":"output_text","text":reply}]
    }});
    let first = format!("{}{response}\n", snapshot(&s, CHOICE));
    s.apply(&db, Action::Sync(first.as_bytes(), at())).await?;
    db.drain().await?;
    let before = db.recall(s.project, Lens::default()).await?;
    assert_eq!(before.evidence.len(), 2);
    let source = before
        .evidence
        .iter()
        .find(|e| e.message.text == reply)
        .unwrap()
        .message
        .source_id
        .clone();
    // Replay both records beyond the cursor. Forgetting via the reply's ID
    // must hide both originals regardless of which transaction runs first.
    let file = format!("{first}{}{response}\n", prompt("one", CHOICE));
    let barrier = Barrier::new(2);
    let (forgotten, replayed) = tokio::join!(
        async {
            barrier.wait().await;
            s.apply(&db, Action::Forget(&source)).await
        },
        async {
            barrier.wait().await;
            s.apply(&db, Action::Sync(file.as_bytes(), at())).await
        }
    );
    assert_eq!(forgotten?.forgotten, 2);
    assert_eq!(replayed?.offset, file.len());
    for retry in [
        Action::Hook(&live, at()),
        Action::Hook(stop.as_bytes(), at()),
        Action::Sync(file.as_bytes(), at()),
        Action::Forget(&source),
    ] {
        let state = s.apply(&db, retry).await?;
        assert_eq!((state.stored, state.forgotten), (0, 2));
    }
    db.drain().await?;
    let fresh = Store::connect().await?;
    for known_by in [None, Some(at().date_naive())] {
        let view = fresh
            .recall(
                s.project,
                Lens {
                    as_of: None,
                    known_by,
                },
            )
            .await?;
        assert!(view.evidence.is_empty() && view.summary.is_empty() && view.answers.is_empty());
        assert_eq!((view.pending, view.failed), (0, 0));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn only_a_verified_snapshot_can_clear_a_conflicting_appended_record() -> Result<()> {
    let (db, s) = setup("sim-late", "fiction-late").await?;
    let good = snapshot(&s, CHOICE) + &prompt("two", "We chose Rust for this project.");
    s.apply(&db, Action::Sync(good.as_bytes(), at())).await?;
    db.drain().await?;
    let before = db.recall(s.project, Lens::default()).await?;
    let conflict = good.clone() + &prompt("one", OTHER);
    let error = s
        .apply(&db, Action::Sync(conflict.as_bytes(), at()))
        .await
        .unwrap_err();
    assert!(!format!("{error:#}").contains("LakeDB"));
    // Neither a signal nor a rewritten snapshot resolves disagreement.
    assert_eq!(
        s.apply(&db, Action::Hook(&hook(&s, CHOICE), at()))
            .await?
            .conflicts,
        1
    );
    assert!(
        s.apply(&db, Action::Sync(snapshot(&s, OTHER).as_bytes(), at()))
            .await
            .is_err()
    );
    let held = db.recall(s.project, Lens::default()).await?;
    assert!(held.awaiting_transcript && held.answers.is_empty());
    assert_eq!(held.evidence, before.evidence);
    assert!(!serde_json::to_string(&held)?.contains("LakeDB"));
    let verified = s.apply(&db, Action::Sync(good.as_bytes(), at())).await?;
    assert_eq!(
        (verified.conflicts, verified.stored, verified.offset),
        (0, 2, good.len())
    );
    assert_eq!(db.recall(s.project, Lens::default()).await?, before);
    Ok(())
}
