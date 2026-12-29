//! Distinguish excluded input from accepted history that has been forgotten.
//! Inspect committed rows independently of what an ordinary reader can recall.
use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use greg_memory::{
    intake::{Action, Session},
    model::Lens,
    store::Store,
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, env};
use tokio_postgres::{Client, Config, NoTls};

// Markers occur only in dialogue, never in opaque IDs retained for deduplication.
const MARKERS: [&str; 7] = [
    "SprucebirdDB",
    "Ridgeflower",
    "PetalLake",
    "Pinequill",
    "Wrenbrook",
    "Rosefinch",
    "BirchfernDB",
];

async fn check_rows(reader: &Client, markers: &[&str], expected: &[&str]) -> Result<()> {
    let tables = reader
        .query(
            "SELECT quote_ident(relname) FROM pg_class
             WHERE relnamespace='gm'::regnamespace AND relkind IN ('r','p','m')",
            &[],
        )
        .await?;
    ensure!(!tables.is_empty());
    let mut found = BTreeSet::new();
    for table in tables {
        let table: &str = table.try_get(0)?;
        let sql = format!(
            "SELECT marker FROM unnest($1::text[]) AS markers(marker)
             WHERE EXISTS (SELECT FROM ONLY gm.{table} AS t
                 WHERE strpos(lower(to_jsonb(t)::text), lower(marker)) > 0)"
        );
        for hit in reader.query(&sql, &[&markers]).await? {
            found.insert(hit.try_get::<_, String>(0)?);
        }
    }
    assert_eq!(found, expected.iter().map(|s| s.to_string()).collect());
    Ok(())
}

fn pair(id: &str, turn: &str, prompt: &str, reply: &str) -> [Vec<u8>; 2] {
    [
        json!({"hook_event_name":"UserPromptSubmit", "session_id":id,
            "turn_id":turn, "cwd":"/demo/Atlas", "prompt":prompt}),
        json!({"hook_event_name":"Stop", "session_id":id, "turn_id":turn,
            "cwd":"/demo/Atlas", "last_assistant_message":reply}),
    ]
    .map(|value| value.to_string().into_bytes())
}

fn header(id: &str) -> String {
    let row = json!({"type":"session_meta", "payload":{"id":id,
        "thread_source":"user", "originator":"Codex Desktop", "cwd":"/demo/Atlas"}});
    format!("{row}\n")
}

fn transcript_prompt(turn: &str, prompt: &str, at: DateTime<Utc>) -> Value {
    json!({"type":"response_item", "timestamp":at, "payload":{
        "type":"message", "id":format!("u-{turn}"), "role":"user",
        "content":[{"type":"input_text", "text":prompt}],
        "internal_chat_message_metadata_passthrough":{"turn_id":turn, "content_item_kinds":["text"]}
    }})
}

fn transcript_reply(turn: &str, reply: &str, at: DateTime<Utc>) -> Value {
    json!({"type":"response_item", "timestamp":at, "payload":{
        "type":"message", "id":format!("a-{turn}"), "role":"assistant", "phase":"final_answer",
        "content":[{"type":"output_text", "text":reply}]
    }})
}

fn transcript_pair(turn: &str, prompt: &str, reply: &str, at: DateTime<Utc>) -> String {
    let user = transcript_prompt(turn, prompt, at);
    let assistant = transcript_reply(turn, reply, at);
    format!("{user}\n{assistant}\n")
}

async fn setup() -> Result<(Store, Client)> {
    let database = env::var("GM_DATABASE")?;
    ensure!(database.starts_with("gm27_test_"));
    let db = Store::connect().await?;
    db.init().await?;
    let (reader, connection) = Config::new()
        .host_path(env::var("GM_SOCKET")?)
        .port(env::var("GM_PORT")?.parse()?)
        .dbname(&database)
        .user("gm_local")
        .options("-c default_transaction_read_only=on -c search_path=pg_catalog")
        .connect(NoTls)
        .await?;
    tokio::spawn(connection);
    Ok((db, reader))
}

// Only visibility may change. Compare every accepted field, including the
// original words, speaker, native IDs, revisions, timestamps, claims and receipts.
async fn accepted_turn(
    reader: &Client,
    session: &Session<'_>,
    forgotten: bool,
) -> Result<Vec<Value>> {
    let rows = reader.query(
        "SELECT jsonb_build_object(
            'speaker', to_jsonb(o)-'forgotten_at', 'source', to_jsonb(s), 'history', to_jsonb(h),
            'receipt', to_jsonb(r), 'origin', to_jsonb(l), 'slot', to_jsonb(i)-'state'
         ) AS admitted, o.forgotten_at IS NOT NULL AS forgotten,
            o.revoked_at IS NOT NULL AS revoked, i.state,
            (SELECT count(*) FROM gm.memory_events e
             WHERE e.project=o.project AND e.source_id=o.source_id AND e.action='forgotten') AS events
         FROM gm.origins o JOIN gm.sources s USING (project,source_id)
         JOIN gm.requests r USING (project,source_id,revision)
         JOIN gm.claim_history h ON (h.project,h.source_id,h.revision,h.extractor_version)
            = (s.project,s.source_id,s.revision,s.extractor_version) AND h.claims=s.claims
         JOIN gm.locations l ON l.project=o.project AND l.source_id=o.source_id AND l.revision IS NULL
         JOIN gm.intake_slots i ON i.source_id=o.source_id
         WHERE o.project=$1 AND i.session_id=$2 AND i.turn_id='turn-1'
         ORDER BY i.part,s.revision,r.request_id",
        &[&session.project, &session.id],
    ).await?;
    assert_eq!(rows.len(), 2, "expected the original prompt and reply");
    let mut admitted = Vec::new();
    for row in rows {
        assert_eq!(row.try_get::<_, bool>("forgotten")?, forgotten);
        assert!(!row.try_get::<_, bool>("revoked")?);
        assert_eq!(row.try_get::<_, i64>("events")?, i64::from(forgotten));
        assert_eq!(
            row.try_get::<_, &str>("state")?,
            if forgotten { "forgotten" } else { "stored" }
        );
        admitted.push(row.try_get("admitted")?);
    }
    Ok(admitted)
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn forgetting_keeps_originals_but_exclusions_never_enter_storage() -> Result<()> {
    let (db, reader) = setup().await?;
    let session = Session {
        id: "fiction-retention",
        project: "sim-retention",
        projectless: false,
    };
    let [chosen, reply, private, echo, paused, skipped, kept] = MARKERS;
    let at = "2027-01-04T12:00:00Z".parse::<DateTime<Utc>>()?;
    let prompt = format!("I chose {chosen} as the database.");
    let turn = pair(session.id, "turn-1", &prompt, reply);
    let sensitive = format!("Fake password: {private}");
    let filtered = pair(session.id, "private", &sensitive, echo);
    let during_pause = pair(session.id, "quiet", paused, skipped);
    let snapshot = header(session.id)
        + &transcript_pair("private", &sensitive, echo, at)
        + &transcript_pair("turn-1", &prompt, reply, at)
        + &transcript_pair("other", kept, "Unrelated reply.", at);
    for raw in &filtered {
        session.apply(&db, Action::Hook(raw, at)).await?;
        check_rows(&reader, &MARKERS, &[]).await?;
    }
    let sync = Action::Sync(snapshot.as_bytes(), at);
    let saved = session.apply(&db, sync).await?;
    assert_eq!((saved.stored, saved.filtered), (4, 2));
    db.drain().await?;
    let before = db.recall(session.project, Lens::default()).await?;
    let source = before
        .evidence
        .iter()
        .find(|e| e.claims.iter().any(|claim| claim.value == chosen))
        .context("the accepted decision must have a stored claim")?;
    let answer = before
        .evidence
        .iter()
        .find(|e| e.message.text == reply)
        .context("missing accepted reply")?;
    let admitted = [chosen, reply, kept];
    let originals = accepted_turn(&reader, &session, false).await?;
    check_rows(&reader, &MARKERS, &admitted).await?;

    let forgotten = session
        .apply(&db, Action::Forget(&source.message.source_id))
        .await?;
    assert_eq!((forgotten.stored, forgotten.forgotten), (2, 2));
    assert_eq!(accepted_turn(&reader, &session, true).await?, originals);
    let visible = db.recall(session.project, Lens::default()).await?;
    assert_eq!(visible.evidence.len(), 2);
    assert!(
        visible
            .evidence
            .iter()
            .all(|e| e.origin.turn_id.as_deref() == Some("other"))
    );
    assert!(visible.answers.is_empty() && visible.summary.is_empty());
    check_rows(&reader, &MARKERS, &admitted).await?;
    db.init().await?;
    // Retrying through the other half of the turn must preserve both
    // receipts and record only the original visibility change.
    session
        .apply(&db, Action::Forget(&answer.message.source_id))
        .await?;
    session.apply(&db, sync).await?;
    assert_eq!(accepted_turn(&reader, &session, true).await?, originals);
    // Retry before pausing to ensure a resume cutoff cannot mask resurrection.
    for raw in turn.iter().chain(&filtered) {
        session.apply(&db, Action::Hook(raw, at)).await?;
        check_rows(&reader, &MARKERS, &admitted).await?;
    }
    session.apply(&db, Action::Pause).await?;
    for raw in &during_pause {
        session.apply(&db, Action::Hook(raw, at)).await?;
        check_rows(&reader, &MARKERS, &admitted).await?;
    }
    let complete = snapshot + &transcript_pair("quiet", paused, skipped, at);
    session
        .apply(&db, Action::Resume(complete.as_bytes(), at))
        .await?;
    check_rows(&reader, &MARKERS, &admitted).await?;
    for raw in &during_pause {
        session.apply(&db, Action::Hook(raw, at)).await?;
        check_rows(&reader, &MARKERS, &admitted).await?;
    }
    let after = session
        .apply(&db, Action::Sync(complete.as_bytes(), at))
        .await?;
    assert_eq!(
        (after.stored, after.forgotten, after.skipped, after.filtered),
        (2, 2, 2, 2)
    );
    db.drain().await?;
    check_rows(&reader, &MARKERS, &admitted).await?;
    assert_eq!(accepted_turn(&reader, &session, true).await?, originals);
    let fresh = Store::connect().await?;
    let day = Some(at.date_naive());
    let personal = fresh.recall_all(Lens::default()).await?;
    let projected = personal
        .iter()
        .find(|v| v.project == session.project)
        .context("the other turn should remain available to personal recall")?;
    assert_eq!(projected.evidence, visible.evidence);
    assert!(projected.answers.is_empty() && projected.summary.is_empty());
    for lens in [
        Lens::default(),
        Lens {
            as_of: day,
            known_by: None,
        },
        Lens {
            as_of: None,
            known_by: day,
        },
    ] {
        let view = fresh.recall(session.project, lens).await?;
        let rendered = serde_json::to_string(&view)?;
        assert_eq!(view.evidence.len(), 2);
        assert!(rendered.contains(kept));
        for marker in [
            chosen,
            reply,
            private,
            echo,
            paused,
            skipped,
            &source.message.source_id,
            &answer.message.source_id,
            &source.origin.message_id,
            &answer.origin.message_id,
        ] {
            assert!(
                !rendered.contains(marker),
                "hidden material appeared in recall"
            );
        }
    }
    Ok(())
}

#[tokio::test]
#[ignore = "requires scripts/lab test"]
async fn signals_keep_text_out_of_storage_until_a_permitted_transcript_arrives() -> Result<()> {
    let (db, reader) = setup().await?;
    let session = Session {
        id: "fiction-signal-retention",
        project: "sim-signal-retention",
        projectless: false,
    };
    let markers = [
        "SilverwoodDB",
        "Goldenbough",
        "Frostwillow",
        "HeathercrestDB",
    ];
    let [choice, echo, attachment, kept] = markers;
    let at = "2027-01-05T12:00:00Z".parse::<DateTime<Utc>>()?;
    let prompt = format!("I chose {choice} as the database.");
    let reply = format!("{echo} confirms {choice}.");
    let signals = pair(session.id, "mixed", &prompt, &reply);
    for (raw, missing) in signals.iter().zip([1, 2]) {
        let status = session.apply(&db, Action::Signal(raw, at)).await?;
        assert_eq!((status.stored, status.missing), (0, missing));
        check_rows(&reader, &markers, &[]).await?;
    }
    db.drain().await?;
    let pending = db.recall(session.project, Lens::default()).await?;
    assert!(
        pending.awaiting_transcript && pending.evidence.is_empty() && pending.answers.is_empty()
    );
    check_rows(&reader, &markers, &[]).await?;

    // The older hook spelling has the same signal-only behavior on another connection.
    let other = Store::connect().await?;
    for raw in &signals {
        let state = session.apply(&other, Action::Hook(raw, at)).await?;
        assert_eq!(state.hook_mode.as_deref(), Some("signal"));
        assert_eq!((state.stored, state.missing), (0, 2));
        check_rows(&reader, &markers, &[]).await?;
    }
    let mut user = transcript_prompt("mixed", &prompt, at);
    user["payload"]["content"] = json!([
        {"type":"input_text", "text":prompt},
        {"type":"input_image", "image_url":attachment}
    ]);
    user["payload"]["internal_chat_message_metadata_passthrough"]["content_item_kinds"] =
        json!(["text", "image"]);
    let assistant = transcript_reply("mixed", &reply, at);
    let excluded = header(session.id) + &format!("{user}\n{assistant}\n");
    let status = session
        .apply(&db, Action::Sync(excluded.as_bytes(), at))
        .await?;
    assert_eq!((status.stored, status.filtered, status.missing), (0, 2, 0));
    check_rows(&reader, &markers, &[]).await?;

    let allowed = format!("I chose {kept} as the database.");
    let [signal, _] = pair(session.id, "plain", &allowed, "");
    let waiting = session.apply(&db, Action::Signal(&signal, at)).await?;
    assert_eq!((waiting.stored, waiting.missing), (0, 1));
    check_rows(&reader, &markers, &[]).await?;
    let row = transcript_prompt("plain", &allowed, at);
    let full = excluded + &format!("{row}\n");
    for _ in 0..2 {
        let status = session
            .apply(&db, Action::Sync(full.as_bytes(), at))
            .await?;
        assert_eq!((status.stored, status.filtered, status.missing), (1, 2, 0));
        db.drain().await?;
        check_rows(&reader, &markers, &[kept]).await?;
        let view = db.recall(session.project, Lens::default()).await?;
        assert!(view.excluded && !view.awaiting_transcript);
        assert_eq!(view.evidence.len(), 1);
        assert_eq!(view.evidence[0].message.text, allowed);
        let decision = view
            .answers
            .iter()
            .find(|a| a.key == "database")
            .context("missing database")?;
        assert_eq!(decision.value.as_deref(), Some(kept));
        assert_eq!(decision.citations.len(), 1);
    }
    Ok(())
}
