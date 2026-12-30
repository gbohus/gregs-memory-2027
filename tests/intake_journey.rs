//! Black-box checks of the local intake contract. Every call starts a new
//! process. Only the disposable database persists between calls.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

const QUESTION: &str = "Could we try Cedar for memory? I’m still comparing engines.";
const REPLY: &str = "I recommend Cedar.";
const CHOICE: &str = "I chose FernDB as the database. We haven’t chosen a memory engine.";
const JAN_3: &str = "2027-01-03T10:00:00Z";
const JAN_4: &str = "2027-01-04T11:00:00Z";
const JAN_5: &str = "2027-01-05T12:00:00Z";

fn gm(args: &[&str], input: &[u8]) -> Result<Value> {
    ensure!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
    let mut child = Command::new(env!("CARGO_BIN_EXE_gm"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().context("no stdin")?.write_all(input)?;
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "gm {args:?} exited with {} ({})",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

struct Session {
    project: &'static str,
    id: &'static str,
}

impl Session {
    fn intake(&self, action: &str, args: &[&str], input: &[u8]) -> Result<Value> {
        let mut cmd = vec![
            "intake",
            action,
            "--project",
            self.project,
            "--session",
            self.id,
        ];
        cmd.extend_from_slice(args);
        gm(&cmd, input)
    }

    fn hook(&self, event: &str, turn: &str, at: &str, text: &str) -> Result<Value> {
        let mut msg = json!({
            "hook_event_name": event, "session_id": self.id, "turn_id": turn,
            "model":"fictional", "cwd":"/demo/Atlas", "permission_mode":"default",
            "transcript_path":null
        });
        match event {
            "UserPromptSubmit" => msg["prompt"] = json!(text),
            "Stop" => {
                msg["last_assistant_message"] = json!(text);
                msg["stop_hook_active"] = json!(false);
            }
            "Interrupt" => {}
            _ => unreachable!(),
        }
        self.intake("hook", &["--at", at], &serde_json::to_vec(&msg)?)
    }

    fn recall(&self, lens: &[&str]) -> Result<Value> {
        let mut cmd = vec!["recall", "--project", self.project];
        cmd.extend_from_slice(lens);
        gm(&cmd, &[])
    }

    fn processed(&self) -> Result<Value> {
        gm(&["worker", "--drain"], &[])?;
        let view = self.recall(&[])?;
        assert_eq!(view["pending"], 0);
        assert_eq!(view["failed"], 0);
        Ok(view)
    }

    fn header(&self) -> String {
        let row = json!({"timestamp":"2027-01-02T08:59:00Z","type":"session_meta",
            "payload":{"id":self.id, "thread_source":"user","originator":"Codex Desktop",
            "history_mode":"paginated","cwd":"/demo/Atlas"}});
        format!("{row}\n")
    }
}

fn prompt(turn: &str, time: &str, text: &str) -> String {
    let row = json!({"timestamp":time,"type":"response_item","payload":{
        "type":"message","id":format!("user-{turn}"),"role":"user",
        "content":[{"type":"input_text","text":text}],
        "internal_chat_message_metadata_passthrough":{"turn_id":turn,"content_item_kinds":["text"]}
    }});
    format!("{row}\n")
}

fn answer<'a>(view: &'a Value, key: &str) -> &'a Value {
    view["answers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["key"] == key)
        .unwrap_or_else(|| panic!("missing answer for {key}"))
}

#[test]
#[ignore = "requires scripts/lab test"]
fn recover_one_missing_prompt_after_a_partial_utf8_write() -> Result<()> {
    let s = Session {
        project: "sim-recover",
        id: "fiction-101",
    };
    s.hook(
        "UserPromptSubmit",
        "turn-1",
        "2027-01-02T09:00:00Z",
        QUESTION,
    )?;
    s.hook("Stop", "turn-1", "2027-01-02T09:05:00Z", REPLY)?;
    let signaled = s.processed()?;
    assert_eq!(signaled["awaiting_transcript"], true);
    assert_eq!(signaled["evidence"], json!([]));
    assert!(!signaled.to_string().contains("Cedar"));
    let snapshot =
        include_str!("fixtures/codex-lab/baseline.jsonl").replace(" for Project Atlas", "");
    let end = snapshot.rfind('’').unwrap() + 1;
    let checkpoint = snapshot.as_bytes()[..end]
        .iter()
        .rposition(|b| *b == b'\n')
        .unwrap()
        + 1;
    s.intake("sync", &["--at", JAN_3], &snapshot.as_bytes()[..checkpoint])?;
    assert_eq!(s.recall(&[])?["pending"], 2);
    let early = s.processed()?;
    let original = early["evidence"].as_array().unwrap();
    assert_eq!(original.len(), 2);
    assert_eq!(original[0]["text"], QUESTION);
    assert_eq!(original[1]["text"], REPLY);
    assert_eq!(original[1]["role"], "agent");
    assert_eq!(answer(&early, "engine")["status"], "open");
    assert_eq!(answer(&early, "suggestion")["status"], "suggested");

    // No hook delivered the second prompt. Stop the next sync halfway
    // through its curly apostrophe, then retry from a fresh process.
    let partial = s.intake("sync", &["--at", JAN_4], &snapshot.as_bytes()[..end])?;
    assert_eq!(partial["offset"], checkpoint);
    assert_eq!(s.intake("status", &[], &[])?["offset"], checkpoint);
    let incomplete = s.processed()?;
    assert_eq!(incomplete["awaiting_transcript"], true);
    assert_eq!(incomplete["evidence"], early["evidence"]);
    assert_eq!(incomplete["answers"], json!([]));
    let receipt = s.intake("sync", &["--at", JAN_4], snapshot.as_bytes())?;
    assert_eq!(receipt["offset"], snapshot.len());
    let recovered = s.processed()?;
    let rows = recovered["evidence"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    let decision = answer(&recovered, "database");
    assert_eq!(decision["status"], "confirmed");
    assert_eq!(decision["value"], "FernDB");
    assert_eq!(decision["citations"].as_array().unwrap().len(), 1);
    assert_eq!(decision["citations"][0]["source_id"], rows[2]["source_id"]);
    assert_eq!(rows[2]["text"], CHOICE);
    assert_eq!(rows[2]["origin"]["conversation_id"], s.id);
    assert_eq!(rows[2]["said_on"], "2027-01-03");
    assert_eq!(rows[2]["learned_on"], "2027-01-04");
    assert_eq!(answer(&recovered, "engine")["status"], "open");
    assert!(
        !s.recall(&["--known-by", "2027-01-03"])?
            .to_string()
            .contains("FernDB")
    );
    assert_eq!(
        answer(&s.recall(&["--as-of", "2027-01-03"])?, "database")["value"],
        "FernDB"
    );

    // A whole-file retry and a delayed hook are still just one decision.
    s.intake("sync", &["--at", JAN_5], snapshot.as_bytes())?;
    s.hook("UserPromptSubmit", "turn-2", JAN_5, CHOICE)?;
    assert_eq!(s.processed()?, recovered);
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn a_recovered_change_blocks_only_the_remaining_step() -> Result<()> {
    let s = Session {
        project: "sim-handoff",
        id: "fiction-102",
    };
    s.hook("UserPromptSubmit", "one", JAN_3, CHOICE)?;
    let first = s.header() + &prompt("one", JAN_3, CHOICE);
    s.intake("sync", &["--at", JAN_3], first.as_bytes())?;
    s.processed()?;
    gm(
        &[
            "plan",
            "--project",
            s.project,
            "--task",
            "H1",
            "--depends",
            "database",
            "--steps",
            "index,prepare",
        ],
        &[],
    )?;
    let complete = |step: &str| {
        gm(
            &[
                "complete",
                "--project",
                s.project,
                "--task",
                "H1",
                "--step",
                step,
            ],
            &[],
        )
    };
    assert_eq!(complete("index")?["recorded"], true);
    let resume = || gm(&["resume", "--project", s.project, "--task", "H1"], &[]);
    assert_eq!(resume()?["next_step"], "prepare");

    // The write exists in the transcript, but only the interrupt arrived.
    s.hook("Interrupt", "two", JAN_4, "")?;
    assert!(resume()?["next_step"].is_null());
    let transcript = first + &prompt("two", JAN_4, "We changed the database to BirchDB.");
    s.intake("sync", &["--at", JAN_5], transcript.as_bytes())?;
    let waiting = resume()?;
    assert!(waiting["next_step"].is_null());
    assert!(!waiting.to_string().contains("FernDB"));
    let latest = s.processed()?;
    assert_eq!(answer(&latest, "database")["value"], "BirchDB");
    assert!(!latest["summary"].to_string().contains("FernDB"));
    let after = resume()?;
    assert_eq!(after["review"]["database"], "changed");
    assert_eq!(after["completed"], json!(["index"]));
    assert_eq!(after["remaining"], json!(["prepare"]));
    assert!(after["next_step"].is_null());
    assert_eq!(complete("index")?["recorded"], false);
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn same_day_switch_ends_the_original_even_after_access_to_the_switch_is_lost() -> Result<()> {
    let s = Session {
        project: "sim-same-day-switch",
        id: "fiction-same-day-switch",
    };
    // Both arrive together. Only the original conversation times establish order.
    let transcript = s.header()
        + &prompt("one", JAN_3, "I chose FernDB as the database.")
        + &prompt(
            "two",
            "2027-01-03T10:15:00Z",
            "We changed the database to JuniperDB.",
        );
    s.intake("sync", &["--at", JAN_4], transcript.as_bytes())?;
    let view = s.processed()?;
    let decision = answer(&view, "database");
    assert_eq!(decision["status"], "confirmed");
    assert_eq!(decision["value"], "JuniperDB");
    let later = decision["citations"][0]["source_id"].as_str().unwrap();
    let trace = gm(&["trace", "--project", s.project, "--query", "FernDB"], &[])?;
    let link = &trace["matches"][0]["superseded_by"][0];
    assert_eq!(link["reason"], "change");
    assert_eq!(link["to"]["source_id"], later);

    gm(
        &["revoke", "--project", s.project, "--source-id", later],
        &[],
    )?;
    let hidden = s.recall(&[])?;
    assert_eq!(hidden["superseded_keys"], json!(["database"]));
    assert_eq!(hidden["answers"], json!([]));
    assert_eq!(hidden["summary"], json!([]));
    assert!(!hidden.to_string().contains("JuniperDB"));
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn reopening_a_choice_later_that_day_leaves_an_independent_decision_intact() -> Result<()> {
    let s = Session {
        project: "sim-reopen",
        id: "fiction-reopen",
    };
    let transcript = s.header()
        + &prompt("one", JAN_3, "I chose FernDB as the database. We chose Go.")
        + &prompt(
            "two",
            "2027-01-03T10:15:00Z",
            "We haven’t chosen a database.",
        );
    s.intake("sync", &["--at", JAN_4], transcript.as_bytes())?;
    let view = s.processed()?;
    let open = answer(&view, "database");
    assert_eq!(open["status"], "open");
    let later = open["citations"][0]["source_id"].as_str().unwrap();
    for action in ["forget", "revoke"] {
        gm(&[action, "--project", s.project, "--source-id", later], &[])?;
        let hidden = s.recall(&[])?;
        assert_eq!(hidden["superseded_keys"], json!(["database"]));
        assert_eq!(hidden["answers"], json!([answer(&view, "language")]));
        assert_eq!(answer(&hidden, "language")["value"], "Go");
        assert!(!hidden["summary"].to_string().contains("FernDB"));
    }
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn pause_and_forget_survive_late_hooks_and_transcript_replay() -> Result<()> {
    let s = Session {
        project: "sim-pause",
        id: "fiction-103",
    };
    let private = "We chose AlderDB as the database.";
    s.hook("UserPromptSubmit", "one", JAN_3, CHOICE)?;
    let first = s.header() + &prompt("one", JAN_3, CHOICE);
    s.intake("sync", &["--at", JAN_3], first.as_bytes())?;
    let before = s.processed()?;
    assert!(before["summary"].to_string().contains("FernDB"));
    let id = before["evidence"][0]["source_id"].as_str().unwrap();
    s.intake("pause", &[], &[])?;
    assert_eq!(s.intake("status", &[], &[])?["paused"], true);
    // No hook arrived while paused. Catch-up must skip that interval too.
    let paused = first + &prompt("two", JAN_4, private);
    let resumed = s.intake("resume", &["--at", JAN_4], paused.as_bytes())?;
    assert_eq!(resumed["paused"], false);
    s.hook("UserPromptSubmit", "two", JAN_5, private)?;
    let later = paused + &prompt("three", JAN_5, "We chose Rust for this project.");
    s.intake("sync", &["--at", JAN_5], later.as_bytes())?;
    let visible = s.processed()?;
    assert!(!visible.to_string().contains("AlderDB"));
    assert_eq!(answer(&visible, "language")["value"], "Rust");

    let receipt = s.intake("forget", &["--source-id", id], &[])?;
    assert_eq!(receipt["forgotten"], 1);
    s.intake("sync", &["--at", JAN_5], later.as_bytes())?;
    s.hook("UserPromptSubmit", "one", JAN_5, CHOICE)?;
    // The assistant's answer first arrives after forgetting. It cannot be
    // admitted as an independent copy of the now-hidden prompt.
    let echo = "Your earlier choice was FernDB.";
    s.hook("Stop", "one", JAN_5, echo)?;
    let reply = json!({"timestamp":JAN_5, "type":"response_item","payload":{
        "type":"message","role":"assistant","phase":"final_answer","id":"answer-one",
        "turn_id":"one", "content":[{"type":"output_text","text":echo}]
    }});
    let delayed = format!("{later}{reply}\n");
    let state = s.intake("sync", &["--at", JAN_5], delayed.as_bytes())?;
    assert_eq!(state["stored"], 1);
    assert_eq!(state["forgotten"], 1);
    assert_eq!(state["missing"], 0);
    let now = s.processed()?;
    assert_eq!(now["evidence"].as_array().unwrap().len(), 1);
    assert_eq!(answer(&now, "language")["value"], "Rust");
    for view in [
        now,
        s.recall(&["--known-by", "2027-01-03"])?,
        s.recall(&["--as-of", "2027-01-04"])?,
    ] {
        for hidden in ["AlderDB", "FernDB", id] {
            assert!(
                !view.to_string().contains(hidden),
                "hidden source returned after replay"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn identical_turns_in_different_conversations_keep_distinct_origins() -> Result<()> {
    let a = Session {
        project: "sim-origins",
        id: "fiction-104",
    };
    let b = Session {
        project: a.project,
        id: "fiction-105",
    };
    for session in [&a, &b, &a] {
        let receipt = session.hook("UserPromptSubmit", "same-turn", JAN_3, CHOICE)?;
        assert!(
            !receipt.to_string().contains("FernDB"),
            "receipt echoed the prompt"
        );
        let file = session.header() + &prompt("same-turn", JAN_3, CHOICE);
        session.intake("sync", &["--at", JAN_3], file.as_bytes())?;
    }
    // Identical words do not prove these messages are copies. A retry of
    // the first message, however, must not create a third original.
    let snapshot = a.processed()?;
    let rows = snapshot["evidence"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    let source = |session: &Session| {
        rows.iter()
            .find(|e| e["origin"]["conversation_id"] == session.id)
            .expect("missing conversation")["source_id"]
            .as_str()
            .unwrap()
    };
    assert_ne!(source(&a), source(&b));
    a.intake("forget", &["--source-id", source(&a)], &[])?;
    let after = b.recall(&[])?;
    assert_eq!(after["evidence"].as_array().unwrap().len(), 1);
    assert_eq!(after["evidence"][0]["source_id"], source(&b));
    assert_eq!(
        answer(&after, "database")["citations"][0]["source_id"],
        source(&b)
    );
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn a_background_hook_has_no_conversation_output_and_ignores_the_supplied_path() -> Result<()> {
    let s = Session {
        project: "sim-quiet",
        id: "fiction-quiet",
    };
    let envelope = json!({
        "hook_event_name":"UserPromptSubmit", "session_id":s.id,
        "turn_id":"one", "cwd":"/demo/Atlas", "prompt":CHOICE,
        "transcript_path":"/demo/does-not-exist.jsonl"
    });
    for _ in 0..2 {
        let result = s.intake(
            "hook",
            &["--at", JAN_3, "--hook-output"],
            &serde_json::to_vec(&envelope)?,
        )?;
        assert_eq!(result, json!({}));
    }
    let state = s.intake("status", &[], &[])?;
    assert_eq!(state["hook_mode"], "signal");
    assert_eq!(state["stored"], 0);
    assert_eq!(state["missing"], 1);
    assert!(s.intake("status", &["--hook-output"], &[]).is_err());
    assert!(!s.processed()?.to_string().contains("FernDB"));
    let file = s.header() + &prompt("one", JAN_3, CHOICE);
    s.intake("sync", &["--at", JAN_3], file.as_bytes())?;
    assert_eq!(answer(&s.processed()?, "database")["value"], "FernDB");
    Ok(())
}
