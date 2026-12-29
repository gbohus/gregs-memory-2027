//! One personal read must keep each group's evidence, timeline and gaps intact.
use anyhow::{Result, ensure};
use chrono::NaiveDate;
use greg_memory::{
    intake::{Action, Session},
    model::{Capture, Lens, Message, Role, Snapshot, Status},
    store::Store,
};
use serde_json::json;

async fn lab() -> Result<Store> {
    ensure!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    Ok(db)
}

fn day(n: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, n).unwrap()
}

fn choice(project: &str, name: &str, said: u32, learned: u32) -> Capture {
    Capture {
        request_id: "shared-receipt".into(),
        origin: None,
        message: Message {
            project: project.into(),
            source_id: "shared-decision".into(),
            revision: 1,
            speaker: "Riley".into(),
            role: Role::Lead,
            text: format!("I chose {name} as the database."),
            said_on: day(said),
            learned_on: day(learned),
        },
    }
}

fn group<'a>(views: &'a [Snapshot], id: &str) -> &'a Snapshot {
    let mut matches = views.iter().filter(|v| v.project == id);
    let view = matches.next().unwrap_or_else(|| panic!("missing {id}"));
    assert!(matches.next().is_none(), "duplicate group {id}");
    view
}

fn confirmed(view: &Snapshot, name: &str) {
    let answer = view.answers.iter().find(|a| a.key == "database").unwrap();
    assert_eq!(answer.status, Status::Confirmed);
    assert_eq!(answer.value.as_deref(), Some(name));
    assert_eq!(answer.citations.len(), 1);
    assert_eq!(view.evidence.len(), 1);
    let original = &view.evidence[0].message;
    assert_eq!(original.project, view.project);
    assert_eq!(answer.citations[0].source_id, original.source_id);
    assert_eq!(answer.citations[0].revision, original.revision);
    assert!(view.summary.iter().any(|line| line.text.contains(name)));
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn future_groups_leave_no_label_and_late_reports_follow_the_requested_clock() -> Result<()> {
    let db = lab().await?;
    let early = "personal-calendar-early";
    let late = "personal-calendar-late";
    let future = "personal-calendar-future";
    db.capture(choice(early, "SeaDB", 2, 2)).await?;
    db.capture(choice(late, "TideDB", 2, 7)).await?;
    db.capture(choice(future, "WaveDB", 7, 7)).await?;
    db.drain().await?;
    confirmed(
        group(&db.recall_all(Lens::default()).await?, future),
        "WaveDB",
    );
    for lens in [
        Lens {
            as_of: Some(day(4)),
            known_by: None,
        },
        Lens {
            as_of: None,
            known_by: Some(day(4)),
        },
        Lens {
            as_of: Some(day(4)),
            known_by: Some(day(4)),
        },
    ] {
        let views = db.recall_all(lens.clone()).await?;
        confirmed(group(&views, early), "SeaDB");
        let wire = serde_json::to_string(&views)?;
        assert!(!wire.contains(future) && !wire.contains("WaveDB"));
        if lens.known_by.is_some() {
            assert!(!wire.contains(late) && !wire.contains("TideDB"));
        } else {
            confirmed(group(&views, late), "TideDB");
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn gaps_and_pending_intake_only_hold_their_own_group() -> Result<()> {
    let db = lab().await?;
    let ready = "personal-still-ready";
    db.capture(choice(ready, "AlderDB", 2, 2)).await?;
    db.drain().await?;
    let expected = db.recall(ready, Lens::default()).await?;
    confirmed(&expected, "AlderDB");
    let s = Session {
        id: "fiction-personal-gap",
        project: "sim-personal-gap",
        projectless: true,
    };
    let at = "2027-01-05T09:00:00Z".parse()?;
    let later = "2027-01-07T09:00:00Z".parse()?;
    let text = "I chose AspenDB as the database.";
    let signal = serde_json::to_vec(&json!({
        "hook_event_name":"UserPromptSubmit","session_id":s.id,"cwd":"/demo/Personal",
        "turn_id":"one","prompt":text
    }))?;
    let header = json!({"type":"session_meta","payload":{
        "id":s.id,"cwd":"/demo/Personal","thread_source":"user","originator":"Codex Desktop"
    }});
    let prompt = json!({"timestamp":"2027-01-05T08:55:00Z","type":"response_item","payload":{
        "type":"message","id":"personal-prompt","role":"user",
        "content":[{"type":"input_text","text":text}],
        "internal_chat_message_metadata_passthrough":{"turn_id":"one","content_item_kinds":["text"]}
    }});
    let transcript = format!("{header}\n{prompt}\n");
    let bytes = transcript.as_bytes();
    for (action, pending) in [
        (Action::Signal(&signal, at), 0),
        (Action::Follow(&bytes[..bytes.len() - 1], at), 0),
        (Action::Follow(bytes, later), 1),
    ] {
        s.apply(&db, action).await?;
        assert!(db.projects().await?.iter().any(|id| id == s.project));
        let views = db.recall_all(Lens::default()).await?;
        assert_eq!(group(&views, ready), &expected);
        let gap = group(&views, s.project);
        assert_eq!(gap.awaiting_transcript, pending == 0);
        assert_eq!(gap.pending, pending);
        assert!(gap.evidence.is_empty() && gap.answers.is_empty() && gap.summary.is_empty());
        assert!(!serde_json::to_string(gap)?.contains("AspenDB"));
        let before = db
            .recall_all(Lens {
                known_by: Some(day(4)),
                as_of: None,
            })
            .await?;
        assert!(!before.iter().any(|v| v.project == s.project));
    }
    db.drain().await?;
    let views = db.recall_all(Lens::default()).await?;
    assert_eq!(group(&views, ready), &expected);
    let recovered = group(&views, s.project);
    confirmed(recovered, "AspenDB");
    let original = &recovered.evidence[0];
    assert_eq!(original.origin.project_id, None);
    assert_eq!(original.origin.conversation_id, s.id);
    assert_eq!(original.message.said_on, day(5));
    assert_eq!(original.message.learned_on, day(7));

    // A partial record alone could carry a correction. Keep the original
    // inspectable but hold its answer until the complete line arrives.
    let end = json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"one"}});
    let unfinished = format!("{transcript}{end}");
    let status = s
        .apply(&db, Action::Follow(unfinished.as_bytes(), later))
        .await?;
    assert!(status.partial && status.missing == 0);
    let partial = db.recall_all(Lens::default()).await?;
    assert_eq!(group(&partial, ready), &expected);
    let held = group(&partial, s.project);
    assert!(held.awaiting_transcript && held.pending == 0);
    assert_eq!(held.evidence, recovered.evidence);
    assert!(held.answers.is_empty() && held.summary.is_empty());
    let complete = format!("{unfinished}\n");
    s.apply(&db, Action::Follow(complete.as_bytes(), later))
        .await?;
    let restored = db.recall_all(Lens::default()).await?;
    assert_eq!(group(&restored, s.project), recovered);
    assert!(db.revoke(s.project, &original.message.source_id).await?);
    assert!(!db.projects().await?.iter().any(|id| id == s.project));
    let remaining = db.recall_all(Lens::default()).await?;
    assert!(!remaining.iter().any(|v| v.project == s.project));
    assert_eq!(group(&remaining, ready), &expected);
    Ok(())
}
