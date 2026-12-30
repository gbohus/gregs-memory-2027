//! Source accounts and authors are independent of display names and permissions.
use anyhow::{Result, ensure};
use greg_memory::{
    codex_sample,
    intake::{Action, Session},
    model::{Lens, Origin, Role, Status},
    store::{LabError, Store},
};
use serde_json::json;

async fn lab() -> Result<Store> {
    ensure!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    Ok(db)
}

#[test]
fn missing_ids_in_old_json_stay_unknown() -> Result<()> {
    let legacy = json!({
        "app":"Codex","workspace_id":"fiction-studio","workspace":"Fictional studio",
        "project_id":null,"project":null,"conversation_id":"fiction-old",
        "conversation":"Riley","message_id":"u1"
    });
    let origin: Origin = serde_json::from_value(legacy.clone())?;
    assert_eq!(
        (origin.actor_id.as_ref(), origin.account_id.as_ref()),
        (None, None)
    );
    assert_eq!(serde_json::to_value(origin)?, legacy);
    let local = Origin::local("atlas", "u1");
    assert!(local.account_id.is_none() && local.actor_id.is_none());
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn replay_cannot_guess_missing_ids_for_legacy_records() -> Result<()> {
    let db = lab().await?;
    let project = "atlas-f1c71003";
    let mut originals = Vec::new();
    for (i, full) in codex_sample::sample(project)?.into_iter().enumerate() {
        let mut old = full.clone();
        let origin = old.origin.as_mut().unwrap();
        // Old sources can lack either identifier or both.
        if i != 1 {
            origin.actor_id = None;
        }
        if i != 2 {
            origin.account_id = None;
        }
        db.capture(old.clone()).await?;
        assert_eq!(db.capture(old.clone()).await?.status, "replayed");
        let err = db.capture(full).await.unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(LabError::Conflict(_))));
        originals.push(old.origin.unwrap());
    }
    db.init().await?;
    db.drain().await?;
    let view = db.recall(project, Lens::default()).await?;
    assert_eq!(view.evidence.len(), originals.len());
    for (item, expected) in view.evidence.iter().zip(originals) {
        assert_eq!(item.origin, expected);
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn validate_and_pin_source_ids_across_replays_and_revisions() -> Result<()> {
    let db = lab().await?;
    let project = "atlas-f1c71001";
    let input = codex_sample::sample(project)?.pop().unwrap();
    for field in ["account_id", "actor_id"] {
        let mut invalid = serde_json::to_value(&input)?;
        invalid["origin"][field] = json!("bad id");
        let err = db
            .capture(serde_json::from_value(invalid)?)
            .await
            .unwrap_err();
        assert!(matches!(err.downcast_ref(), Some(LabError::Invalid(_))));
    }
    assert_eq!(db.capture(input.clone()).await?.status, "accepted");
    assert_eq!(db.capture(input.clone()).await?.status, "replayed");
    for field in ["account_id", "actor_id"] {
        for value in [json!("different"), json!(null)] {
            let mut changed = serde_json::to_value(&input)?;
            changed["origin"][field] = value;
            let err = db
                .capture(serde_json::from_value(changed)?)
                .await
                .unwrap_err();
            assert!(matches!(err.downcast_ref(), Some(LabError::Conflict(_))));
        }
    }
    let mut edit = input.clone();
    edit.message.revision = 2;
    edit.request_id = "change".into();
    edit.origin = None;
    db.capture(edit).await?;
    db.drain().await?;
    let latest = db.recall(project, Lens::default()).await?;
    assert_eq!(latest.evidence.len(), 1);
    assert_eq!(latest.evidence[0].message.revision, 2);
    assert_eq!(latest.evidence[0].origin, input.origin.unwrap());
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn a_shared_display_name_cannot_transfer_authority() -> Result<()> {
    let db = lab().await?;
    let project = "two-robins";
    // Both people use the same account, project, conversation and display name.
    let a = ("first", "2027-01-04");
    let b = ("second", "2027-01-06");
    let promise = "I’ll migrate the app by January 8.";
    let report = "I meant January 11 all along. I completed the migration.";
    for (id, (actor, date), role, text) in [
        ("choice", a, Role::Lead, "I chose FernDB as the database."),
        ("promise", a, Role::Participant, promise),
        ("reopen", b, Role::Lead, "We haven’t chosen a database."),
        ("report", b, Role::Participant, report),
    ] {
        let mut origin = Origin::local(project, id);
        origin.account_id = Some("studio".into());
        origin.actor_id = Some(actor.into());
        db.capture(serde_json::from_value(json!({
            "request_id": id, "origin": origin, "message": {
                "project": project, "source_id": id, "revision": 1,
                "speaker": "Robin", "role": role, "text": text,
                "said_on": date, "learned_on": date
            }
        }))?)
        .await?;
    }
    db.drain().await?;
    let view = db.recall(project, Lens::default()).await?;
    let answer = |key: &str| view.answers.iter().find(|a| a.key == key).unwrap();
    assert_eq!(answer("database").status, Status::Conflict);
    assert_eq!(
        answer("migration.deadline").value.as_deref(),
        Some("2027-01-08")
    );
    assert_eq!(answer("migration.status").status, Status::Reported);
    let trace = db
        .trace_memory(Some(project), None, Some("promise"))
        .await?;
    assert_eq!(trace["matches"][0]["superseded_by"], json!([]));

    for id in ["reopen", "report"] {
        db.revoke(project, id).await?;
    }
    let visible = db.recall(project, Lens::default()).await?;
    assert_eq!(visible.evidence.len(), 2);
    for (key, value) in [("database", "FernDB"), ("migration.deadline", "2027-01-08")] {
        assert!(visible.answers.iter().any(|a| a.key == key
            && a.status == Status::Confirmed
            && a.value.as_deref() == Some(value)));
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn fictional_adapters_agree_on_identity_even_without_a_project() -> Result<()> {
    let db = lab().await?;
    let session = Session {
        project: "sim-source-ids",
        id: "fiction-source-ids",
        projectless: true,
    };
    let transcript = |s: &Session<'_>| {
        let cwd = if s.projectless {
            "/demo/Personal"
        } else {
            "/demo/Atlas"
        };
        include_str!("fixtures/codex-lab/baseline.jsonl")
            .replace("fiction-101", s.id)
            .replace("/demo/Atlas", cwd)
            .replace("I recommend Cedar.", "I am Riley.")
    };
    let raw = transcript(&session);
    let at = "2027-01-04T12:00:00Z".parse()?;
    let hook = serde_json::to_vec(&json!({
        "hook_event_name":"UserPromptSubmit","session_id":session.id,"turn_id":"turn-1",
        "cwd":"/demo/Personal","prompt":"I chose MapleDB as the database."
    }))?;
    for action in [Action::Hook(&hook, at), Action::Signal(&hook, at)] {
        let state = session.apply(&db, action).await?;
        assert_eq!(state.hook_mode.as_deref(), Some("signal"));
        assert_eq!((state.stored, state.missing), (0, 1));
    }
    db.drain().await?;
    let early = db.recall(session.project, Lens::default()).await?;
    assert!(early.awaiting_transcript && early.evidence.is_empty() && early.answers.is_empty());
    session.apply(&db, Action::Sync(raw.as_bytes(), at)).await?;
    // A private reading scope cannot be reused by a named project or another
    // conversation. The original conversation also cannot switch scopes.
    for other in [
        Session {
            project: session.project,
            id: "fiction-other",
            projectless: false,
        },
        Session {
            project: session.project,
            id: "fiction-personal2",
            projectless: true,
        },
        Session {
            project: "sim-other",
            id: session.id,
            projectless: true,
        },
    ] {
        let other_raw = transcript(&other);
        assert!(
            other
                .apply(&db, Action::Sync(other_raw.as_bytes(), at))
                .await
                .is_err()
        );
    }
    session.apply(&db, Action::Hook(&hook, at)).await?;
    let replay = session
        .apply(&db, Action::Follow(raw.as_bytes(), at))
        .await?;
    assert_eq!((replay.stored, replay.missing, replay.conflicts), (3, 0, 0));
    db.drain().await?;
    let view = db.recall(session.project, Lens::default()).await?;
    assert!(!serde_json::to_string(&view)?.contains("MapleDB"));
    let fixture = codex_sample::sample("atlas-f1c71002")?;
    let [user, reply, later] = &view.evidence[..] else {
        anyhow::bail!("expected exactly three synthetic messages")
    };
    for (item, expected) in view.evidence.iter().zip(fixture) {
        let source = expected.origin.unwrap();
        assert!(item.origin.project_id.is_none() && item.origin.project.is_none());
        assert_eq!(item.origin.conversation_id, session.id);
        assert_eq!(item.origin.account_id, source.account_id);
        assert_eq!(item.origin.actor_id, source.actor_id);
        assert_eq!(item.message.role, expected.message.role);
    }
    assert_eq!(user.origin.turn_id.as_deref(), Some("turn-1"));
    assert_eq!(user.origin.message_id, "msg_u01");
    assert_eq!(reply.message.text, "I am Riley.");
    assert_eq!(reply.message.role, Role::Agent);
    assert!(user.origin.account_id.is_some());
    assert_eq!(user.origin.account_id, reply.origin.account_id);
    assert!(user.origin.actor_id.is_some() && reply.origin.actor_id.is_some());
    assert_ne!(user.origin.actor_id, reply.origin.actor_id);
    assert_eq!(user.origin.actor_id, later.origin.actor_id);
    Ok(())
}
