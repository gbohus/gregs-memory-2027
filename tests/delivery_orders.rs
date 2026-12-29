//! Exhaustive orderings of three deliveries for a completed or interrupted turn.
//! The original transcript stays chronological. Only delivery order varies.
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Days, Utc};
use greg_memory::{
    intake::{Action, Session},
    model::{Kind, Lens, Role, Status},
    store::Store,
};
use serde_json::json;

const BASE: &str = include_str!("fixtures/codex-lab/baseline.jsonl");

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn signal_order_and_restarts_preserve_one_authoritative_decision() -> Result<()> {
    ensure!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let mut db = Store::connect().await?;
    db.init().await?;
    let at: DateTime<Utc> = "2027-01-04T12:00:00Z".parse()?;
    let said: DateTime<Utc> = "2027-01-03T10:00:00Z".parse()?;
    for interrupted in [false, true] {
        // P = prompt signal, E = Stop or Interrupt signal, T = full transcript.
        for order in ["PET", "PTE", "EPT", "ETP", "TPE", "TEP"] {
            let case = format!("order-{interrupted}-{order}");
            let id = format!("fiction-{case}");
            let project = format!("sim-{case}");
            let session = Session {
                project: &project,
                id: &id,
                projectless: false,
            };
            // A signal carrying different words cannot establish the decision.
            let prompt = json!({"session_id":id, "cwd":"/demo/Atlas","turn_id":"turn-2",
                "hook_event_name":"UserPromptSubmit","prompt":"I chose OakDB as the database."});
            let mut end = json!({"session_id":id, "cwd":"/demo/Atlas","turn_id":"turn-2"});
            let last = if interrupted {
                end["hook_event_name"] = json!("Interrupt");
                json!({"type":"event_msg","payload":{"type":"turn_aborted","turn_id":"turn-2"}})
            } else {
                let reply = "I chose ElmDB as the database.";
                end["hook_event_name"] = json!("Stop");
                end["last_assistant_message"] = json!(reply);
                json!({"type":"response_item","timestamp":"2027-01-03T10:01:00Z",
                  "payload":{"type":"message","role":"assistant","id":"msg_a02",
                  "phase":"final_answer","content":[{"type":"output_text","text":reply}]}})
            };
            let header = BASE.lines().next().unwrap().replace("fiction-101", &id);
            let original = BASE.lines().last().unwrap();
            let transcript = format!("{header}\n{original}\n{last}\n");
            let (prompt, end) = (serde_json::to_vec(&prompt)?, serde_json::to_vec(&end)?);
            let deliver = |event, observed| match event {
                'P' => Action::Signal(&prompt, observed),
                'E' => Action::Signal(&end, observed),
                'T' => Action::Follow(transcript.as_bytes(), observed),
                _ => unreachable!(),
            };
            let expected = if interrupted { 1 } else { 2 };
            let mut received = false;
            for (i, event) in order.chars().enumerate() {
                if i == 2 {
                    // Retry the first delivery from a new store before the third arrives.
                    db = Store::connect().await?;
                    db.init().await?;
                    session
                        .apply(&db, deliver(order.chars().next().unwrap(), at))
                        .await?;
                }
                let state = session.apply(&db, deliver(event, at)).await?;
                received |= event == 'T';
                let count = if received { expected } else { 0 };
                assert_eq!(state.stored, count, "{case} after {event}");
                if !received {
                    let waiting = db.recall(&project, Lens::default()).await?;
                    assert!(
                        waiting.awaiting_transcript && waiting.answers.is_empty(),
                        "{case}"
                    );
                }
                if i == 2 {
                    assert_eq!(state.interrupted, i64::from(interrupted), "{case}");
                }
            }
            db.drain().await?;
            let view = db.recall(&project, Lens::default()).await?;
            assert!(!view.awaiting_transcript && !view.excluded, "{case}");
            assert_eq!(view.evidence.len() as i64, expected, "{case}");
            let lead = &view.evidence[0];
            assert_eq!(lead.message.role, Role::Lead);
            assert_eq!(lead.origin.message_id, "msg_u02");
            assert_eq!(lead.origin.sent_at, Some(said));
            if !interrupted {
                assert_eq!(view.evidence[1].message.role, Role::Agent);
                assert_eq!(view.evidence[1].origin.message_id, "msg_a02");
            }
            let answer = view
                .answers
                .iter()
                .find(|a| a.key == "database")
                .context(case.clone())?;
            assert_eq!(answer.status, Status::Confirmed, "{case}");
            assert_eq!(answer.value.as_deref(), Some("FernDB"), "{case}");
            assert_eq!(answer.citations.len(), 1, "{case}");
            let cite = &answer.citations[0];
            assert_eq!(cite.source_id, lead.message.source_id);
            assert_eq!(
                (cite.speaker.as_str(), cite.revision, cite.kind),
                ("Riley", 1, Kind::Decision)
            );
            assert_eq!(
                (cite.said_on, cite.learned_on),
                (said.date_naive(), at.date_naive())
            );

            // Retry in reverse the next day. No change to dates, sources or pending work.
            for event in order.chars().rev() {
                session
                    .apply(&db, deliver(event, at + Days::new(1)))
                    .await?;
            }
            assert_eq!(db.recall(&project, Lens::default()).await?, view, "{case}");
        }
    }
    Ok(())
}
