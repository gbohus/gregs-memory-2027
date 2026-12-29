//! Synthetic end-to-end checks for the transcript, short briefing and supported claims.
use anyhow::Result;
use chrono::NaiveDate;
use greg_memory::{codex_sample, demo, model::*, store::Store};

async fn lab() -> Result<Store> {
    assert!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    Ok(db)
}
fn date(n: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, n).unwrap()
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn follow_original_through_quote_edit_and_withdrawal() -> Result<()> {
    let db = lab().await?;
    let project = demo::create(&db, "trace").await?;
    db.drain().await?;
    let latest = db.recall(&project, Lens::default()).await?;
    assert_eq!(latest.evidence.len(), 3);
    assert_eq!(
        latest
            .evidence
            .iter()
            .map(|e| e.message.source_id.as_str())
            .collect::<Vec<_>>(),
        ["msg_u01", "msg_a01", "msg_u02"],
        "order by native time, not message ID"
    );
    assert!(latest.evidence[0].origin.sent_at < latest.evidence[1].origin.sent_at);
    let choice = latest.answers.iter().find(|a| a.key == "database").unwrap();
    assert_eq!(choice.value.as_deref(), Some("FernDB"));
    assert_eq!(choice.citations.len(), 1);
    let cite = &choice.citations[0];
    let original = latest
        .evidence
        .iter()
        .find(|e| e.message.source_id == cite.source_id)
        .unwrap();
    assert_eq!(original.origin.app, "Codex");
    assert_eq!(original.origin.project.as_deref(), Some("Atlas"));
    assert_eq!(original.origin.conversation, "Database review");
    assert_eq!(original.origin.message_id, "msg_u02");
    assert_eq!(original.references.len(), 1);
    assert_eq!(original.references[0].app, "Slack");
    assert_eq!(original.references[0].project, None);
    let sentence = latest
        .summary
        .iter()
        .find(|s| s.text.contains("FernDB"))
        .unwrap();
    assert_eq!(
        sentence.sources,
        vec![SourceRef {
            source_id: cite.source_id.clone(),
            revision: 1
        }]
    );
    for lens in [
        Lens {
            as_of: Some(date(3)),
            known_by: None,
        },
        Lens {
            known_by: Some(date(3)),
            as_of: None,
        },
    ] {
        let before = db.recall(&project, lens).await?;
        assert!(!serde_json::to_string(&before)?.contains("Slack"));
    }
    let mut edit = Capture {
        message: original.message.clone(),
        origin: None,
        request_id: "edit".into(),
    };
    edit.message.revision = 2;
    edit.message.learned_on = date(6);
    edit.message.text = "We chose LakeDB as the database for Project Atlas.".into();
    db.capture(edit.clone()).await?;
    let pending = db.recall(&project, Lens::default()).await?;
    assert_eq!(pending.pending, 1);
    assert!(pending.answers.is_empty() && pending.summary.is_empty());
    db.drain().await?;
    let corrected = db.recall(&project, Lens::default()).await?;
    let now = serde_json::to_string(&corrected)?;
    assert!(!now.contains("FernDB") && !now.contains("Slack") && now.contains("LakeDB"));
    let amended = corrected
        .evidence
        .iter()
        .find(|e| e.message.source_id == cite.source_id)
        .unwrap();
    assert_eq!(amended.origin, original.origin);
    assert!(
        amended.references.is_empty(),
        "a quote of revision one cannot verify revision two"
    );
    let old = Lens {
        known_by: Some(date(4)),
        as_of: None,
    };
    let then = db.recall(&project, old.clone()).await?;
    assert_eq!(then.evidence, latest.evidence);
    assert!(db.revoke(&project, &cite.source_id).await?);
    assert!(db.capture(edit).await.is_err());
    for lens in [Lens::default(), old] {
        let view = db.recall(&project, lens).await?;
        let serialized = serde_json::to_string(&view)?;
        for hidden in ["FernDB", "LakeDB", "Slack", "quote-104", "msg_u02"] {
            assert!(!serialized.contains(hidden), "unexpected {hidden}");
        }
        assert_eq!(view.evidence.len(), 2);
        assert!(
            view.answers
                .iter()
                .any(|a| a.key == "engine" && a.status == Status::Open)
        );
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn misleading_generated_summary_cannot_approve_a_choice() -> Result<()> {
    let db = lab().await?;
    let project = "atlas-a1b2c3d4";
    let mut records = codex_sample::sample(project)?;
    records.retain(|r| r.message.source_id != "msg_u02");
    for rec in &records {
        db.capture(rec.clone()).await?;
    }
    db.drain().await?;
    let correct = db.recall(project, Lens::default()).await?;
    assert!(!correct.summary.is_empty());
    let mut tampered = correct.clone();
    let false_text = "We chose Cedar as the memory engine.";
    tampered.summary[0].text = false_text.into();
    // Neither an external briefing nor a stored claim can be passed as part of a capture.
    let mut forged = serde_json::to_value(&records[0])?;
    forged["summary"] = serde_json::to_value(&tampered.summary)?;
    assert!(serde_json::from_value::<Capture>(forged).is_err());
    // Even a second agent paraphrasing the summary is still only an agent.
    let mut quote = records
        .iter()
        .find(|c| c.message.role == Role::Agent)
        .unwrap()
        .clone();
    quote.message.source_id = "quote".into();
    quote.request_id = "relay".into();
    quote.message.text = false_text.into();
    quote.origin.as_mut().unwrap().message_id = "quote".into();
    db.capture(quote).await?;
    db.drain().await?;
    let fresh = db.recall(project, Lens::default()).await?;
    assert!(fresh.answers.iter().all(|a| a.status != Status::Confirmed));
    assert_eq!(
        fresh
            .answers
            .iter()
            .find(|a| a.key == "engine")
            .unwrap()
            .status,
        Status::Open
    );
    assert_eq!(fresh.summary, correct.summary);
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn native_identity_never_comes_from_display_text() -> Result<()> {
    let db = lab().await?;
    let project = "atlas-dd12abc2";
    let rec = codex_sample::sample(project)?.pop().unwrap();
    db.capture(rec.clone()).await?;
    let mut dupe = rec.clone();
    dupe.request_id = "other-receipt".into();
    dupe.message.source_id = "other-source".into();
    assert!(
        db.capture(dupe.clone()).await.is_err(),
        "native address reused"
    );
    let mut forged = rec.clone();
    forged.origin.as_mut().unwrap().workspace_id = "unrelated".into();
    assert!(
        db.capture(forged).await.is_err(),
        "source moved to another workspace"
    );
    // The same visible workspace name and message ID in a different tenant may be legitimate.
    dupe.origin.as_mut().unwrap().workspace_id = "another-account".into();
    db.capture(dupe).await?;
    db.drain().await?;
    let view = db.recall(project, Lens::default()).await?;
    assert_eq!(view.evidence.len(), 2);
    assert_ne!(
        view.evidence[0].origin.workspace_id,
        view.evidence[1].origin.workspace_id
    );
    Ok(())
}
