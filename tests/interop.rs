//! Process-level checks of the CLI and MCP stdio wire format against a disposable
//! PostgreSQL database. A scripted client cannot establish automatic tool use.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(10);

// Read stdout independently so a forgotten flush fails the test instead of
// hanging the suite. Reap the child even if an assertion fails mid-session.
struct Gm {
    child: Child,
    lines: Receiver<io::Result<String>>,
}
impl Drop for Gm {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Gm {
    fn start(args: &[&str]) -> Result<Self> {
        assert!(std::env::var("GM_DATABASE")?.starts_with("gm27_test_"));
        let mut child = Command::new(env!("CARGO_BIN_EXE_gm"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().unwrap();
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, lines })
    }

    fn mcp(project: Option<&str>) -> Result<Self> {
        let client = match project {
            Some(project) => Self::start(&["mcp", "--project", project])?,
            None => Self::start(&["mcp"])?,
        };
        client.initialize()
    }

    fn initialize(mut self) -> Result<Self> {
        let init = self.request(
            1,
            "initialize",
            json!({
                "protocolVersion":"2025-11-25", "capabilities":{},
                "clientInfo":{"name":"fictional-reader","version":"1"}
            }),
        )?;
        assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
        self.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
        Ok(self)
    }

    fn send(&mut self, message: Value) -> Result<()> {
        writeln!(self.child.stdin.as_mut().unwrap(), "{message}")?;
        Ok(())
    }

    fn request(&mut self, id: u32, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params}))?;
        let line = self.lines.recv_timeout(WAIT).context("no MCP response")??;
        let reply: Value = serde_json::from_str(&line)?;
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], id);
        Ok(reply)
    }

    fn recall(&mut self, id: u32, args: Value) -> Result<Value> {
        self.call(id, "recall", args)
    }

    fn resume(&mut self, id: u32, task: &str) -> Result<Value> {
        self.call(id, "resume_task", json!({"task_id":task}))
    }

    // Other tests in the same disposable database may fill the first page.
    fn review_work(&mut self, mut id: u32) -> Result<Vec<Value>> {
        let mut tasks = Vec::new();
        let mut args = json!({});
        loop {
            let page = self.call(id, "review_work", args.clone())?;
            let expected = match args["cursor"].as_str() {
                Some(cursor) => cli(&["review-work", "--cursor", cursor])?,
                None => cli(&["review-work"])?,
            };
            assert_eq!(page, expected);
            tasks.extend_from_slice(page["tasks"].as_array().context("missing tasks")?);
            let Some(cursor) = page["next_cursor"].as_str() else {
                return Ok(tasks);
            };
            assert_ne!(args["cursor"], cursor, "stalled work cursor");
            args = json!({"cursor":cursor});
            id += 1;
        }
    }

    fn call(&mut self, id: u32, name: &str, args: Value) -> Result<Value> {
        let reply = self.request(id, "tools/call", json!({"name":name,"arguments":args}))?;
        let result = &reply["result"];
        assert_eq!(result["isError"], false, "{name} request {id} failed");
        let contents = result["content"].as_array().context("missing content")?;
        assert_eq!(contents.len(), 1);
        assert_eq!(contents[0]["type"], "text");
        Ok(serde_json::from_str(
            contents[0]["text"].as_str().context("missing text")?,
        )?)
    }

    fn close(mut self) -> Result<String> {
        drop(self.child.stdin.take());
        let until = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait()? {
                ensure!(status.success(), "gm exited with {status}");
                break;
            }
            ensure!(Instant::now() < until, "gm did not exit after EOF");
            thread::sleep(Duration::from_millis(5));
        }
        Ok(self
            .lines
            .iter()
            .collect::<io::Result<Vec<_>>>()?
            .join("\n"))
    }
}

fn cli(args: &[&str]) -> Result<Value> {
    Ok(serde_json::from_str(&Gm::start(args)?.close()?)?)
}

fn project_in<'a>(bundle: &'a Value, project: &str) -> Result<&'a Value> {
    bundle["projects"]
        .as_array()
        .context("missing projects")?
        .iter()
        .find(|s| s["project"] == project)
        .with_context(|| format!("missing project {project}"))
}

fn capture(project: &str, name: &str) -> Result<Value> {
    capture_at(project, name, None)
}

fn capture_at(project: &str, name: &str, origin: Option<&Value>) -> Result<Value> {
    let mut writer = Gm::start(&["capture"])?;
    let qualifier = if origin.is_some_and(|o| o["project_id"].is_null()) {
        ""
    } else {
        " for Project Lantern"
    };
    writer.send(json!({
        "request_id":"publish-l3", "origin":origin, "message":{
            "project":project, "source_id":"L3", "revision":1, "speaker":"Riley",
            "role":"lead", "said_on":"2027-01-03", "learned_on":"2027-01-03",
            "text":format!("Today, January 3, I chose {name} as the database{qualifier}.\nWe haven’t chosen a memory engine.")
        }
    }))?;
    Ok(serde_json::from_str(&writer.close()?)?)
}

#[test]
#[ignore = "requires scripts/lab test"]
fn cli_receipt_precedes_processing_and_survives_a_new_process() -> Result<()> {
    let project = "lantern-a0101121";
    assert_eq!(
        capture(project, "ForestDB")?,
        json!({"status":"accepted","source_id":"L3","revision":1})
    );
    assert_eq!(capture(project, "ForestDB")?["status"], "replayed");
    let command = ["recall", "--project", project];
    let queued = cli(&command)?;
    assert_eq!(queued["pending"], 1);
    assert_eq!(queued["answers"], json!([]));
    // A targeted search must distinguish "not ready" from a negative lookup,
    // without returning unprocessed text or identifying an unmatched group.
    let mut reader = Gm::mcp(None)?;
    let hit = reader.recall(1, json!({"query":"ForestDB"}))?;
    assert_eq!(hit["projects"], json!([]));
    assert_eq!(hit["search_incomplete"], true);
    assert!(!hit.to_string().contains(project));
    cli(&["worker", "--drain"])?;
    let ready = reader.recall(2, json!({"query":"ForestDB"}))?;
    assert!(
        project_in(&ready, project)?["answers"]
            .to_string()
            .contains("ForestDB")
    );
    reader.close()?;
    let complete = cli(&command)?;
    assert_eq!(complete["pending"], 0);
    assert_eq!(complete["failed"], 0);
    assert_eq!(complete["evidence"].as_array().unwrap().len(), 1);
    assert!(
        complete["answers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["key"] == "database"
                && a["status"] == "confirmed"
                && a["value"] == "ForestDB")
    );
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn mcp_retry_preserves_one_assistant_reply_without_creating_a_user_decision() -> Result<()> {
    let project = "lantern-writer";
    let other = "lantern-writer-other";
    let body = "I chose BirchDB as the database.";
    let args = json!({
        "conversation_id":"fiction-writer", "message_id":"reply-1",
        "said_on":"2027-01-04", "final_reply":body,
    });
    let mut personal = args.clone();
    personal["project"] = json!(project);
    let mut writer = Gm::start(&["mcp", "--allow-write"])?.initialize()?;
    let saved = writer.call(2, "write_memory", personal)?;
    assert_eq!(saved["status"], "accepted");
    assert!(!saved.to_string().contains("BirchDB"));
    writer.close()?;

    // A reconnect after a lost receipt must reuse the original identity.
    let mut bound = Gm::start(&["mcp", "--allow-write", "--project", project])?.initialize()?;
    let retry = bound.call(2, "write_memory", args.clone())?;
    assert_eq!(retry["status"], "replayed");
    assert_eq!(retry["source_id"], saved["source_id"]);
    assert_eq!(retry["revision"], saved["revision"]);
    assert!(!retry.to_string().contains("BirchDB"));
    for (id, message, text, extra) in [
        (3, "reply-1", "I chose WillowDB as the database.", None),
        (
            4,
            "reply-2",
            "I chose ElmDB as the database.",
            Some(("role", "lead")),
        ),
        (
            5,
            "reply-3",
            "I chose PineDB as the database.",
            Some(("project", other)),
        ),
        (
            6,
            "reply-4",
            "I chose FirDB. Fake password: fictional-marker",
            None,
        ),
    ] {
        let mut invalid = args.clone();
        invalid["message_id"] = json!(message);
        invalid["final_reply"] = json!(text);
        if let Some((key, value)) = extra {
            invalid[key] = json!(value);
        }
        let rejected = bound.request(
            id,
            "tools/call",
            json!({
                "name":"write_memory", "arguments":invalid,
            }),
        )?;
        assert_eq!(rejected["result"]["isError"], true, "write {id}");
        assert!(!rejected.to_string().contains(text));
        assert!(!rejected.to_string().contains("fictional-marker"));
    }
    bound.close()?;
    let mut reader = Gm::mcp(None)?;
    let scope = json!({"project":project});
    let queued = reader.recall(2, scope.clone())?;
    assert_eq!(queued["pending"], 1);
    assert!(queued["answers"].as_array().unwrap().is_empty());
    cli(&["worker", "--drain"])?;
    let ready = reader.recall(3, scope)?;
    let evidence = ready["evidence"]
        .as_array()
        .context("missing saved reply")?;
    assert_eq!(evidence.len(), 1);
    let original = &evidence[0];
    assert_eq!(original["source_id"], saved["source_id"]);
    assert_eq!(original["revision"], saved["revision"]);
    assert_eq!(original["text"], body);
    assert_eq!(original["speaker"], "Assistant");
    assert_eq!(original["role"], "agent");
    assert_eq!(
        original["origin"]["conversation_id"],
        args["conversation_id"]
    );
    assert_eq!(original["origin"]["message_id"], args["message_id"]);
    assert_eq!(ready["answers"][0]["status"], "suggested");
    assert_eq!(ready["answers"][0]["value"], "BirchDB");
    let foreign = reader.recall(4, json!({"project":other}))?;
    assert_eq!(foreign["evidence"], json!([]));
    reader.close()?;
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn projectless_mcp_replies_keep_conversation_groups_separate() -> Result<()> {
    let mut writer = Gm::start(&["mcp", "--allow-write"])?.initialize()?;
    let reply = json!({
        "project":null, "conversation_id":"fiction-personal-a", "message_id":"answer-1",
        "said_on":"2027-01-04", "final_reply":"I chose BirchDB as the database."
    });
    let first = writer.call(2, "write_memory", reply.clone())?;
    let group = first["project"].as_str().context("missing read scope")?;
    assert_eq!(first["status"], "accepted");
    let retry = writer.call(3, "write_memory", reply.clone())?;
    assert_eq!(retry["status"], "replayed");
    assert_eq!(retry["project"], group);
    assert_eq!(retry["source_id"], first["source_id"]);
    let mut other = reply.clone();
    other["conversation_id"] = json!("fiction-personal-b");
    let second = writer.call(4, "write_memory", other.clone())?;
    assert_ne!(second["project"], group);
    other["message_id"] = json!("answer-2");
    assert_eq!(
        writer.call(5, "write_memory", other)?["project"],
        second["project"]
    );

    // Missing scope must not default to personal. Nor can a writer give a
    // group a native project, change attribution, or overwrite a delivery.
    let mut missing = reply.clone();
    missing.as_object_mut().unwrap().remove("project");
    let mut forged = missing.clone();
    forged["project"] = json!(group);
    forged["message_id"] = json!("answer-3");
    let mut impersonated = reply.clone();
    impersonated["actor_id"] = json!("riley");
    impersonated["message_id"] = json!("answer-4");
    let mut changed = reply.clone();
    changed["final_reply"] = json!("I chose PineDB as the database.");
    for (id, args) in [(6, missing), (7, forged), (8, impersonated), (9, changed)] {
        let rejected = writer.request(
            id,
            "tools/call",
            json!({"name":"write_memory","arguments":args}),
        )?;
        assert_eq!(rejected["result"]["isError"], true, "write {id}");
    }
    writer.close()?;

    // A named project sharing only the prefix still accepts a bound writer,
    // but a bound writer cannot use null to escape into a separate group.
    let mut bound =
        Gm::start(&["mcp", "--allow-write", "--project", "mcp-chat-team"])?.initialize()?;
    let rejected = bound.request(
        2,
        "tools/call",
        json!({"name":"write_memory","arguments":reply}),
    )?;
    assert_eq!(rejected["result"]["isError"], true);
    bound.close()?;
    cli(&["worker", "--drain"])?;
    let mut reader = Gm::mcp(Some(group))?;
    let snapshot = reader.recall(2, json!({}))?;
    assert_eq!(snapshot["evidence"].as_array().unwrap().len(), 1);
    let original = &snapshot["evidence"][0];
    assert_eq!(original["role"], "agent");
    assert_eq!(original["speaker"], "Assistant");
    let origin = &original["origin"];
    assert_eq!(origin.get("project"), Some(&Value::Null));
    assert_eq!(origin.get("project_id"), Some(&Value::Null));
    assert_eq!(origin["conversation_id"], reply["conversation_id"]);
    assert_eq!(origin["message_id"], reply["message_id"]);
    assert_eq!(origin["actor_id"], "assistant");
    assert_eq!(snapshot["answers"][0]["status"], "suggested");
    reader.close()?;
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn same_mcp_session_honors_the_bound_project_and_rechecks_revocation() -> Result<()> {
    let project = "lantern-a0101122";
    let control = "lantern-a0101123";
    let mut assistant = Gm::start(&["capture"])?;
    assistant.send(json!({
        "request_id":"publish-l2", "message":{
            "project":project,"source_id":"L2","revision":1,"speaker":"Assistant",
            "role":"agent","said_on":"2027-01-02","learned_on":"2027-01-02",
            "text":"I recommend Cedar."
        }
    }))?;
    assert_eq!(
        serde_json::from_str::<Value>(&assistant.close()?)?["status"],
        "accepted"
    );
    capture(project, "RiverDB")?;
    capture(control, "PostgreSQL")?;
    cli(&["worker", "--drain"])?;
    let mut client = Gm::mcp(Some(project))?;
    let listed = client.request(2, "tools/list", json!({}))?;
    let tools = listed["result"]["tools"].as_array().unwrap();
    for tool in tools {
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        assert!(tool["inputSchema"]["properties"].get("project").is_none());
    }

    let first = client.recall(3, json!({}))?;
    assert_eq!(first, cli(&["recall", "--project", project])?);
    assert_eq!(first["project"], project);
    assert!(!first.to_string().contains("PostgreSQL"));
    let answers = first["answers"].as_array().unwrap();
    let choice = answers.iter().find(|a| a["key"] == "database").unwrap();
    assert_eq!(choice["status"], "confirmed");
    assert_eq!(choice["value"], "RiverDB");
    assert_eq!(choice["effective_on"], "2027-01-03");
    assert!(choice["reason"].is_null());
    assert_eq!(choice["citations"][0]["speaker"], "Riley");
    assert_eq!(choice["citations"][0]["source_id"], "L3");
    assert_eq!(choice["citations"][0]["revision"], 1);
    assert!(
        answers
            .iter()
            .any(|a| a["key"] == "engine" && a["status"] == "open")
    );
    let foreign = client.request(
        4,
        "tools/call",
        json!({"name":"recall","arguments":{"project":control}}),
    )?;
    assert_eq!(foreign["result"]["isError"], true);
    assert!(!foreign.to_string().contains("PostgreSQL"));
    let write = client.request(5, "tools/call", json!({"name":"capture","arguments":{}}))?;
    assert_eq!(write["error"]["code"], -32602);

    let then = json!({"known_by":"2027-01-03","as_of":"2027-01-03"});
    assert_eq!(client.recall(6, then.clone())?["answers"], first["answers"]);
    assert_eq!(
        cli(&["revoke", "--project", project, "--source-id", "L3"])?["revoked"],
        true
    );
    for (id, lens) in [(7, json!({})), (8, then)] {
        let hidden = client.recall(id, lens)?;
        assert_eq!(hidden["project"], project);
        assert_eq!(hidden["evidence"].as_array().unwrap().len(), 1);
        assert_eq!(hidden["evidence"][0]["source_id"], "L2");
        assert_eq!(hidden["answers"].as_array().unwrap().len(), 1);
        assert_eq!(hidden["answers"][0]["status"], "suggested");
        assert_eq!(hidden["answers"][0]["value"], "Cedar");
        for forbidden in ["RiverDB", "PostgreSQL", "L3", "Riley"] {
            assert!(!hidden.to_string().contains(forbidden));
        }
    }
    assert!(client.close()?.is_empty(), "unexpected trailing stdout");
    assert!(
        cli(&["recall", "--project", control])?
            .to_string()
            .contains("PostgreSQL")
    );
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn personal_recall_keeps_identical_source_ids_in_their_own_projects() -> Result<()> {
    let first = "lantern-a0101126";
    let second = "lantern-a0101127";
    let unfiled = "conversation-a0101128";
    let origin = json!({
        "app":"Fictional Codex", "account_id":"lab-owner", "actor_id":"riley",
        "workspace_id":"local", "workspace":"Fictional workspace",
        "project_id":null, "project":null, "conversation_id":unfiled,
        "conversation":"Standalone discussion", "message_id":"L3"
    });
    capture(first, "EmberDB")?;
    capture(second, "PetalDB")?;
    capture_at(unfiled, "DuneDB", Some(&origin))?;
    cli(&["worker", "--drain"])?;

    let mut client = Gm::mcp(None)?;
    let listed = client.request(2, "tools/list", json!({}))?;
    let tools = listed["result"]["tools"].as_array().unwrap();
    for tool in tools {
        let fields = &tool["inputSchema"]["properties"];
        assert_eq!(fields["project"]["type"], "string");
        assert!(fields.get("role").is_none());
        if tool["name"] == "recall" {
            for field in ["query", "source_id", "after_source"] {
                assert_eq!(fields[field]["type"], "string");
            }
        }
    }

    let all = cli(&["recall"])?;
    let personal = client.recall(3, json!({}))?;
    assert_eq!(all["scope"], "all");
    assert_eq!(personal["scope"], "all");
    for (id, project, database) in [
        (4, first, "EmberDB"),
        (5, second, "PetalDB"),
        (6, unfiled, "DuneDB"),
    ] {
        let scoped = project_in(&all, project)?;
        assert_eq!(scoped, &cli(&["recall", "--project", project])?);
        assert_eq!(scoped, &client.recall(id, json!({"project":project}))?);
        // The complete lab suite can exceed the MCP response limit.
        if personal["too_large"] == true {
            assert!(all.to_string().len() > 128 * 1024);
            let ids = personal["project_ids"].as_array().unwrap();
            assert!(ids.contains(&json!(project)));
        } else {
            assert_eq!(scoped, project_in(&personal, project)?);
        }
        let choice = scoped["answers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|answer| answer["key"] == "database")
            .unwrap();
        assert_eq!(choice["status"], "confirmed");
        assert_eq!(choice["value"], database);
        assert_eq!(choice["citations"].as_array().unwrap().len(), 1);
        let citation = &choice["citations"][0];
        assert_eq!(citation["source_id"], "L3");
        assert_eq!(citation["revision"], 1);
        assert_eq!(citation["value"], database);
        let evidence = &scoped["evidence"][0];
        if project == unfiled {
            assert_eq!(evidence["origin"], origin);
        } else {
            assert_eq!(evidence["origin"]["project_id"], project);
        }
        assert_eq!(evidence["source_id"], citation["source_id"]);
        assert!(evidence["text"].as_str().unwrap().contains(database));
    }

    cli(&["revoke", "--project", first, "--source-id", "L3"])?;
    let after = client.recall(7, json!({}))?;
    assert_eq!(after["scope"], "all");
    assert!(!after.to_string().contains("EmberDB"));
    // Withdrawing an original also hides its group in an old directory.
    let then = cli(&["recall", "--known-by", "2027-01-03"])?;
    assert!(!then.to_string().contains(first));
    assert_eq!(project_in(&then, second)?["evidence"][0]["source_id"], "L3");
    let hidden = client.recall(8, json!({"project":first}))?;
    for field in ["evidence", "answers", "summary"] {
        assert_eq!(hidden[field], json!([]));
    }
    for (id, project) in [(9, second), (10, unfiled)] {
        let kept = client.recall(id, json!({"project":project}))?;
        assert_eq!(&kept, project_in(&all, project)?);
        if after["too_large"] != true {
            assert_eq!(&kept, project_in(&after, project)?);
        }
    }
    let denied = client.request(
        11,
        "tools/call",
        json!({"name":"recall","arguments":{"role":"admin"}}),
    )?;
    assert_eq!(denied["result"]["isError"], true);
    for forbidden in ["EmberDB", "PetalDB", "DuneDB", "lab-owner"] {
        assert!(!denied.to_string().contains(forbidden));
    }
    assert!(client.close()?.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn historical_words_match_one_sentence_without_reviving_a_parked_choice() -> Result<()> {
    let project = "offline-books";
    let original =
        "I chose ElmDB as the database because remote libraries were lending books offline.";
    let change = "We changed the database to OakDB.";
    let distractor = "The libraries needed repairs. The bank was lending to farmers.";
    for (scope, source, day, text) in [
        (project, "first", "2027-01-03", original),
        (project, "switch", "2027-01-04", change),
        ("town-news", "first", "2027-01-03", distractor),
    ] {
        let mut writer = Gm::start(&["capture"])?;
        writer.send(json!({
            "request_id":source, "message":{
                "project":scope,"source_id":source,"revision":1,"speaker":"Riley","role":"lead",
                "said_on":day,"learned_on":day,"text":text
            }
        }))?;
        writer.close()?;
    }
    cli(&["worker", "--drain"])?;
    cli(&["forget", "--project", project, "--source-id", "first"])?;

    let mut reader = Gm::mcp(None)?;
    let literal = reader.call(2, "trace_memory", json!({"query":"library lend"}))?;
    assert_eq!(literal["matches"], json!([]));
    let words = json!({"words":"library lend"});
    let history = reader.call(3, "trace_memory", words.clone())?;
    assert_eq!(history["matches"].as_array().unwrap().len(), 1);
    let hit = &history["matches"][0];
    assert_eq!(hit["project"], project);
    assert_eq!(hit["text"], original);
    assert_eq!(hit["dormant"], true);
    assert_eq!(hit["current"][0]["value"], "OakDB");
    let link = &hit["superseded_by"][0];
    assert_eq!(link["reason"], "change");
    assert_eq!(link["to"], json!({"source_id":"switch","revision":1}));

    cli(&["revoke", "--project", project, "--source-id", "first"])?;
    let hidden = reader.call(4, "trace_memory", words)?;
    assert_eq!(hidden["matches"], json!([]));
    reader.close()?;
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn matching_an_old_source_preserves_the_latest_choice_and_rechecks_access() -> Result<()> {
    let project = "lantern-a0101130";
    let control = "lantern-a0101131";
    let origin = json!({
        "app":"Fictional Codex", "workspace_id":"local", "workspace":"Fictional workspace",
        "project_id":project, "project":"Lantern", "conversation_id":"lab-a0101130",
        "conversation":"Saffron harbor", "message_id":"L3"
    });
    capture_at(project, "SundialDB", Some(&origin))?;
    capture(control, "AstrolabeDB")?;
    let mut writer = Gm::start(&["capture"])?;
    writer.send(json!({
        "request_id":"publish-l4", "message":{
            "project":project,"source_id":"L4","revision":1,"speaker":"Riley","role":"lead",
            "said_on":"2027-01-04","learned_on":"2027-01-04",
            "text":"We changed the database to CompassDB."
        }
    }))?;
    writer.close()?;
    cli(&["worker", "--drain"])?;

    let mut client = Gm::mcp(None)?;
    let mut bound = Gm::mcp(Some(project))?;
    let query = json!({"query":"sunDIALdb"});
    let selector = json!({"project":project,"source_id":"L3"});
    let result = client.recall(2, query.clone())?;
    assert_eq!(result["projects"].as_array().unwrap().len(), 1);
    let hit = project_in(&result, project)?;
    assert_eq!(hit["evidence_complete"], false);
    assert_eq!(hit["evidence"].as_array().unwrap().len(), 1);
    assert_eq!(hit["evidence"][0]["source_id"], "L3");
    assert!(
        hit["evidence"][0]["text"]
            .as_str()
            .unwrap()
            .contains("SundialDB")
    );
    let choice = hit["answers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|answer| answer["key"] == "database")
        .unwrap();
    assert_eq!(choice["value"], "CompassDB");
    assert_eq!(choice["status"], "confirmed");
    assert_eq!(choice["citations"][0]["source_id"], "L4");
    let full = bound.recall(2, json!({}))?;
    assert_eq!(hit["answers"], full["answers"]);
    assert_eq!(hit["summary"], full["summary"]);

    let provenance = client.recall(3, json!({"query":"SAFFRON HARBOR"}))?;
    for selected in [
        project_in(&provenance, project)?.clone(),
        client.recall(4, selector.clone())?,
        bound.recall(3, json!({"source_id":"L3"}))?,
    ] {
        assert_eq!(selected["evidence"], hit["evidence"]);
        assert_eq!(selected["answers"], hit["answers"]);
    }
    let speaker = client.recall(5, json!({"project":project,"query":"rILeY"}))?;
    assert_eq!(speaker["evidence"], full["evidence"]);
    let other = json!({"project":control,"source_id":"L3"});
    let untouched = client.recall(6, other.clone())?;
    assert!(untouched.to_string().contains("AstrolabeDB"));
    assert!(!untouched.to_string().contains("SundialDB"));
    for (id, literal) in [(7, "Sundial.B"), (8, "Sundial_%")] {
        assert_eq!(
            client.recall(id, json!({"query":literal}))?["projects"],
            json!([])
        );
    }

    let then = json!({"project":project,"query":"SundialDB","known_by":"2027-01-03"});
    let historical = client.recall(9, then.clone())?;
    assert!(historical["answers"].to_string().contains("SundialDB"));
    assert!(!historical.to_string().contains("CompassDB"));

    // The original moves off page one, but a later decision must still be
    // traceable through the parked revisions. These are edits of one account.
    for revision in 2..=12 {
        let mut writer = Gm::start(&["capture"])?;
        writer.send(json!({
            "request_id":format!("edit-{revision}"),"message":{
                "project":project, "source_id":"L3", "revision":revision, "speaker":"Riley",
                "role":"lead", "said_on":"2027-01-03", "learned_on":"2027-01-05",
                "text":format!("We chose SundialDB{revision} as the database.")
            }
        }))?;
        writer.close()?;
    }
    cli(&["worker", "--drain"])?;
    cli(&["forget", "--project", project, "--source-id", "L3"])?;
    let first = bound.call(20, "trace_memory", json!({"source_id":"L3"}))?;
    let mut second = selector.clone();
    second["cursor"] = first["next_cursor"].clone();
    let rest = client.call(21, "trace_memory", second.clone())?;
    let revisions: Vec<_> = [&first, &rest]
        .into_iter()
        .flat_map(|page| page["matches"].as_array().unwrap())
        .map(|r| r["revision"].as_i64().unwrap())
        .collect();
    assert_eq!(revisions, (1..=12).rev().collect::<Vec<_>>());
    let original = json!({"source_id":"L3","revision":1});
    let exact = bound.call(22, "trace_memory", original.clone())?;
    let earlier = &exact["matches"][0];
    assert!(earlier["text"].as_str().unwrap().contains("SundialDB"));
    assert_eq!(earlier["dormant"], true);
    assert_eq!(earlier["current"][0]["value"], "CompassDB");
    assert_eq!(earlier["superseded_by"][0]["to"]["revision"], 2);
    assert!(
        client.recall(23, query.clone())?["projects"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    cli(&["revoke", "--project", project, "--source-id", "L3"])?;
    let stale = client.request(
        24,
        "tools/call",
        json!({"name":"trace_memory","arguments":second}),
    )?;
    assert_eq!(stale["result"]["isError"], true);
    assert!(!stale.to_string().contains("SundialDB"));
    assert_eq!(
        bound.call(25, "trace_memory", original)?["matches"],
        json!([])
    );
    assert_eq!(client.recall(10, query)?["projects"], json!([]));
    let absent = bound.recall(4, json!({"source_id":"absent"}))?;
    assert_eq!(absent["evidence"], json!([]));
    assert!(!absent.to_string().contains("SundialDB"));
    assert!(absent.to_string().contains("CompassDB"));
    assert_eq!(client.recall(11, selector)?, absent);
    assert_eq!(bound.recall(5, json!({"source_id":"L3"}))?, absent);
    assert_eq!(bound.recall(6, json!({"query":"SundialDB"}))?, absent);
    assert_eq!(client.recall(12, other)?, untouched);
    let hidden = client.recall(13, then)?;
    for field in ["evidence", "answers", "summary"] {
        assert_eq!(hidden[field], json!([]));
    }
    assert_eq!(
        client.recall(14, json!({"query":"Saffron harbor"}))?["projects"],
        json!([])
    );
    client.close()?;
    bound.close()?;
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn personal_recall_rejects_ambiguous_or_invalid_selectors() -> Result<()> {
    let mut client = Gm::mcp(None)?;
    for (id, args) in [
        (
            2,
            json!({"project":"lantern","query":"Riley","source_id":"L3"}),
        ),
        (3, json!({"after_source":"L3"})),
        (4, json!({"source_id":"L3"})),
        (5, json!({"query":""})),
        (6, json!({"query":"é".repeat(129)})),
    ] {
        let reply = client.request(id, "tools/call", json!({"name":"recall","arguments":args}))?;
        assert_eq!(reply["result"]["isError"], true, "accepted {args}");
    }
    let boundary = client.recall(7, json!({"query":"é".repeat(128)}))?;
    assert_eq!(boundary["projects"], json!([]));
    client.close()?;
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn task_id_recovers_only_the_current_permitted_handoff_without_recording_work() -> Result<()> {
    let project = "lantern-a0101124";
    let control = "lantern-a0101125";
    capture(project, "RiverDB")?;
    capture(control, "PostgreSQL")?;
    cli(&["worker", "--drain"])?;
    for (scope, task) in [(project, "X17"), (control, "X17"), (control, "Z43")] {
        cli(&[
            "plan",
            "--project",
            scope,
            "--task",
            task,
            "--depends",
            "database",
            "--steps",
            "inventory,prepare",
        ])?;
    }
    cli(&[
        "complete",
        "--project",
        project,
        "--task",
        "X17",
        "--step",
        "inventory",
    ])?;

    let mut client = Gm::mcp(Some(project))?;
    let first = client.resume(2, "X17")?;
    assert_eq!(first["project"], project);
    assert_eq!(first["completed"], json!(["inventory"]));
    assert_eq!(first["next_step"], "prepare");
    assert_eq!(first["current"][0]["value"], "RiverDB");
    assert_eq!(
        first,
        cli(&["resume", "--project", project, "--task", "X17"])?
    );
    assert!(!first.to_string().contains("PostgreSQL"));

    // Start without a task or project ID. Keep this same reader open across
    // both a changed dependency and completed work in the other project.
    let mut personal = Gm::mcp(None)?;
    let before = personal.review_work(100)?;
    assert!(
        before.iter().any(|t| t["project"] == project
            && t["task_id"] == "X17"
            && t["next_step"] == "prepare")
    );
    assert!(
        before
            .iter()
            .any(|t| t["project"] == control && t["task_id"] == "Z43")
    );
    let ambiguous = personal.resume(2, "X17")?;
    assert_eq!(ambiguous, cli(&["resume", "--task", "X17"])?);
    assert_eq!(ambiguous["ambiguous"], true);
    assert_eq!(ambiguous["task_id"], "X17");
    assert_eq!(ambiguous.get("next_step"), Some(&Value::Null));
    for scope in [project, control] {
        assert!(
            ambiguous["project_ids"]
                .as_array()
                .unwrap()
                .contains(&json!(scope))
        );
    }
    let selected = json!({"task_id":"X17", "project":project});
    assert_eq!(personal.call(3, "resume_task", selected.clone())?, first);
    let unique = personal.resume(4, "Z43")?;
    assert_eq!(unique, cli(&["resume", "--task", "Z43"])?);
    assert_eq!(unique["project"], control);
    assert_eq!(unique["next_step"], "inventory");
    assert_eq!(unique["current"][0]["value"], "PostgreSQL");
    for (task, step) in [
        ("X17", "inventory"),
        ("Z43", "inventory"),
        ("Z43", "prepare"),
    ] {
        cli(&[
            "complete",
            "--project",
            control,
            "--task",
            task,
            "--step",
            step,
        ])?;
    }

    for (id, args) in [
        (3, json!({"task_id":"Z43"})),
        (4, json!({"task_id":"X17","project":control})),
    ] {
        let denied = client.request(
            id,
            "tools/call",
            json!({"name":"resume_task","arguments":args}),
        )?;
        assert_eq!(denied["result"]["isError"], true);
        for forbidden in [control, "PostgreSQL", "Z43", "inventory"] {
            assert!(!denied.to_string().contains(forbidden));
        }
    }
    let write = client.request(
        5,
        "tools/call",
        json!({"name":"complete","arguments":{"task_id":"X17","step":"prepare"}}),
    )?;
    assert_eq!(write["error"]["code"], -32602);
    let mut edit = Gm::start(&["capture"])?;
    edit.send(json!({
        "request_id":"edit-l3", "message":{
            "project":project, "source_id":"L3", "revision":2, "speaker":"Riley",
            "role":"lead", "said_on":"2027-01-03", "learned_on":"2027-01-04",
            "text":"I chose BirchDB as the database for Project Lantern."
        }
    }))?;
    edit.close()?;
    let waiting = client.resume(6, "X17")?;
    assert_eq!(waiting["review"]["database"], "processing");
    assert_eq!(waiting["current"], json!([]));
    assert_eq!(waiting["state"], "processing");
    assert!(waiting["next_step"].is_null());
    cli(&["worker", "--drain"])?;
    let changed = client.resume(7, "X17")?;
    assert_eq!(changed["review"]["database"], "changed");
    assert_eq!(changed["current"][0]["value"], "BirchDB");
    assert_eq!(changed["current"][0]["citations"][0]["revision"], 2);
    // The source ID alone now points to the new decision. A new reader must
    // be able to retrieve the exact earlier text without guessing by date.
    let planned = &changed["planned_sources"]["database"][0];
    assert_eq!(planned, &json!({"source_id":"L3","revision":1}));
    let earlier = client.call(11, "trace_memory", planned.clone())?;
    assert!(
        earlier["matches"][0]["text"]
            .as_str()
            .unwrap()
            .contains("RiverDB")
    );
    assert_eq!(changed["state"], "paused_for_review");
    assert!(changed["next_step"].is_null());

    let after = personal.review_work(200)?;
    let relevant: Vec<_> = after
        .iter()
        .filter(|t| t["project"] == project || t["project"] == control)
        .collect();
    assert_eq!(relevant.len(), 2, "finished Z43 must disappear");
    for (scope, state, next) in [
        (project, "changed", None),
        (control, "unchanged", Some("prepare")),
    ] {
        let task = relevant.iter().find(|t| t["project"] == scope).unwrap();
        assert_eq!(task["task_id"], "X17");
        assert_eq!(task["completed_count"], 1);
        assert_eq!(task["remaining_count"], 1);
        assert_eq!(task["review"]["database"], state);
        assert_eq!(
            task["state"],
            if next.is_some() {
                "ready"
            } else {
                "paused_for_review"
            }
        );
        assert_eq!(task.get("next_step"), Some(&json!(next)));
    }
    let bound = client.call(9, "review_work", json!({}))?;
    assert_eq!(bound, cli(&["review-work", "--project", project])?);
    assert_eq!(bound["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(bound["tasks"][0]["project"], project);
    let denied = client.request(
        10,
        "tools/call",
        json!({"name":"review_work","arguments":{"project":control}}),
    )?;
    assert_eq!(denied["result"]["isError"], true);
    assert!(!denied.to_string().contains(control));

    cli(&["revoke", "--project", project, "--source-id", "L3"])?;
    let hidden = client.resume(8, "X17")?;
    assert_eq!(personal.call(5, "resume_task", selected)?, hidden);
    assert!(personal.close()?.is_empty());
    assert_eq!(hidden["review"]["database"], "unavailable");
    assert_eq!(hidden["current"], json!([]));
    assert!(hidden["next_step"].is_null());
    assert_eq!(hidden["completed"], json!(["inventory"]));
    assert_eq!(hidden["remaining"], json!(["prepare"]));
    for forbidden in ["RiverDB", "BirchDB", "PostgreSQL", "L3", "Riley"] {
        assert!(!hidden.to_string().contains(forbidden));
    }
    assert!(client.close()?.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires scripts/lab test"]
fn only_a_related_choice_surfaces_a_pattern_and_never_as_a_rule() -> Result<()> {
    let project = "quiet-2027";
    for (id, text, day) in [
        ("p1", "I prefer Rust.", 2),
        ("p2", "I usually prefer Rust.", 3),
        ("p3", "Use Python by default for new services.", 5),
    ] {
        let mut gm = Gm::start(&["capture"])?;
        let date = format!("2027-01-{day:02}");
        gm.send(json!({
            "request_id":id, "message":{
                "project":project,"source_id":id,"revision":1,"speaker":"Riley","role":"lead",
                "said_on":date,"learned_on":date,"text":text
            }
        }))?;
        gm.close()?;
    }
    cli(&["worker", "--drain"])?;
    let mut client = Gm::mcp(Some(project))?;
    let normal = client.recall(2, json!({"known_by":"2027-01-04"}))?;
    assert!(normal["answers"].as_array().unwrap().is_empty());
    assert!(!normal.to_string().contains("Rust"));
    let related = client.recall(3, json!({"known_by":"2027-01-04","decision":"language"}))?;
    assert_eq!(related["answers"][0]["value"], "Rust");
    assert_eq!(related["answers"][0]["status"], "suggested");
    assert_eq!(
        related["answers"][0]["citations"].as_array().unwrap().len(),
        2
    );
    let after = client.recall(4, json!({}))?;
    assert_eq!(after["answers"][0]["value"], "Python");
    assert_eq!(after["answers"][0]["key"], "default.language.new_services");
    assert_eq!(after["answers"][0]["status"], "confirmed");
    assert!(!after.to_string().contains("Rust"));

    // A text match or exact source ID must not bypass the same presentation rule.
    let mut personal = Gm::mcp(None)?;
    let mut query = json!({"known_by":"2027-01-04","query":"usually prefer Rust"});
    let quiet = personal.recall(2, query.clone())?;
    assert!(
        !quiet["projects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["project"] == project)
    );
    let mut selector = json!({"known_by":"2027-01-04","source_id":"p2"});
    let hidden = client.recall(5, selector.clone())?;
    assert_eq!(hidden["evidence"], json!([]));
    assert!(!hidden.to_string().contains("Rust"));
    query["decision"] = json!("language");
    selector["decision"] = json!("language");
    let visible = personal.recall(3, query)?;
    for hit in [
        project_in(&visible, project)?.clone(),
        client.recall(6, selector)?,
    ] {
        assert_eq!(hit["answers"], related["answers"]);
        assert_eq!(hit["evidence"].as_array().unwrap().len(), 1);
        assert_eq!(hit["evidence"][0]["source_id"], "p2");
    }
    personal.close()?;
    client.close()?;
    Ok(())
}
