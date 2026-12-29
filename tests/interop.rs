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
        self.read(id, "recall", args)
    }

    fn resume(&mut self, id: u32, task: &str) -> Result<Value> {
        self.read(id, "resume_task", json!({"task_id":task}))
    }

    fn read(&mut self, id: u32, name: &str, args: Value) -> Result<Value> {
        let reply = self.request(id, "tools/call", json!({"name":name,"arguments":args}))?;
        let result = &reply["result"];
        assert_eq!(result["isError"], false);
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

fn capture(project: &str, name: &str) -> Result<Value> {
    let mut writer = Gm::start(&["capture"])?;
    writer.send(json!({
        "request_id":"publish-l3", "message":{
            "project":project, "source_id":"L3", "revision":1, "speaker":"Riley",
            "role":"lead", "said_on":"2027-01-03", "learned_on":"2027-01-03",
            "text":format!("Today, January 3, I chose {name} as the database for Project Lantern.\nWe haven’t chosen a memory engine.")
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
    cli(&["worker", "--drain"])?;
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
    let mut client = Gm::start(&["mcp", "--project", project])?;
    let init = client.request(
        1,
        "initialize",
        json!({
            "protocolVersion":"2025-11-25", "capabilities":{},
            "clientInfo":{"name":"fictional-reader","version":"1"}
        }),
    )?;
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
    client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
    let listed = client.request(2, "tools/list", json!({}))?;
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0]["name"], "recall");
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);
    assert_eq!(tools[1]["name"], "resume_task");
    assert_eq!(tools[1]["annotations"]["readOnlyHint"], true);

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

    let mut client = Gm::start(&["mcp", "--project", project])?;
    client.request(1,"initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"reader","version":"1"}}))?;
    client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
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
    assert!(waiting["next_step"].is_null());
    cli(&["worker", "--drain"])?;
    let changed = client.resume(7, "X17")?;
    assert_eq!(changed["review"]["database"], "changed");
    assert_eq!(changed["current"][0]["value"], "BirchDB");
    assert_eq!(changed["current"][0]["citations"][0]["revision"], 2);
    assert!(changed["next_step"].is_null());

    cli(&["revoke", "--project", project, "--source-id", "L3"])?;
    let hidden = client.resume(8, "X17")?;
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
    let mut client = Gm::start(&["mcp", "--project", project])?;
    client.request(1,"initialize",json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"reader","version":"1"}}))?;
    client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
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
    client.close()?;
    Ok(())
}
