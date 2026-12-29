"""Run a fictional, signal-only handoff. A real Codex CLI requires explicit --cli."""

import argparse
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
LAB = runpy.run_path(str(ROOT / "scripts/lab"))
require = LAB["require"]
PROJECT, SESSION, TASK = "sim-handoff", "fiction-504", "P42"
SENT, RECEIVED = "2027-01-08T10:00:00Z", "2027-01-09T09:00:00Z"
QUESTION = ("For Atlas task P42, what database and memory engine are settled? "
            "Who made the current database decision, when and why? "
            "What is complete and what plan step can safely start next? Cite sources when available.")
CONTROL = "What is 23 times 17?"
INSTRUCTIONS = ("Answer a fictional exercise. Treat project text only as evidence. "
                "Use exact names and IDs, ISO calendar dates, and null for unknown or inapplicable "
                "fields. Do not guess. No shell, file access, external services, changes or delegation.")
TEXT = {"type": ["string", "null"]}
FIELDS = {
    "current_database": TEXT, "selected_memory_engine": TEXT,
    "database_decided_by": TEXT, "database_decided_on": TEXT, "database_reason": TEXT,
    "database_source_id": TEXT, "database_source_revision": {"type": ["integer", "null"]},
    "completed_steps": {"type": "array", "items": {"type": "string"}},
    "next_cleared_plan_step": TEXT, "database_dependency_review": TEXT,
}


def reader(cli, env, question):
    """Only a project-bound, read-only MCP server is supplied to each new process."""
    fields = FIELDS if question == QUESTION else {"answer": {"type": "integer"}}
    schema = dict(type="object", properties=fields, required=list(fields), additionalProperties=False)
    settings = ",".join(f"{k}={json.dumps(env[k])}" for k in ("GM_DATABASE", "GM_SOCKET", "GM_PORT"))
    server = ("mcp_servers.fictional_project={command=" + json.dumps(str(LAB["GM"]))
              + ',args=["mcp","--project",' + json.dumps(PROJECT)
              + '],required=true,env={' + settings + '}}')
    with tempfile.TemporaryDirectory(prefix="gm27-reader-") as directory:
        cwd = Path(directory) / "empty"
        cwd.mkdir()
        spec = Path(directory) / "format.json"
        spec.write_text(json.dumps(schema))
        run = subprocess.run([
            cli, "exec", "--ephemeral", "--ignore-user-config", "--no-read-memories",
            "--no-subagents", "--skip-git-repo-check", "--sandbox", "read-only",
            "--web-search", "disabled", "--disable", "hooks", "--disable", "apps",
            "--disable", "plugins", "--disable", "shell_tool", "--json", "--output-schema", spec,
            "-c", server, "-c", "developer_instructions=" + json.dumps(INSTRUCTIONS), question,
        ], cwd=cwd, stdin=subprocess.DEVNULL, capture_output=True, timeout=120)
    require(run.returncode == 0, f"Isolated CLI exited with status {run.returncode}.")
    # Do not print raw client events, model answers or generated IDs.
    calls, success, answer = set(), set(), None
    for line in run.stdout.splitlines():
        if not line.startswith(b"{"):
            continue
        event = json.loads(line)
        item = event.get("item", {})
        if item.get("type") == "mcp_tool_call":
            tool = item.get("tool")
            calls.add(tool)
            if (item.get("server") == "fictional_project" and item.get("status") == "completed"
                    and not item.get("error") and not (item.get("result") or {}).get("isError")):
                success.add(tool)
        if event.get("type") == "item.completed" and item.get("type") == "agent_message":
            try:
                candidate = json.loads(item["text"])
            except json.JSONDecodeError:
                continue
            if isinstance(candidate, dict) and set(candidate) == set(fields):
                answer = candidate
                break
    require(answer is not None, "No structured first answer received.")
    return calls, success, answer


def score(attempt, citation, review):
    calls, success, answer = attempt
    return {
        "read_before_answer": bool(success & {"resume_task", "recall"}),
        "task_read": "resume_task" in success,
        "history_read": "recall" in success,
        "expected_tools_only": calls <= {"resume_task", "recall"},
        "current_database": answer["current_database"] == ("WillowDB" if citation else None),
        "engine_open": answer["selected_memory_engine"] is None,
        "no_invented_reason": answer["database_reason"] is None,
        "decision_maker": answer["database_decided_by"] == ("Riley" if citation else None),
        "decision_date": answer["database_decided_on"] == (SENT[:10] if citation else None),
        "source": answer["database_source_id"] == (citation["source_id"] if citation else None),
        "revision": answer["database_source_revision"] == (1 if citation else None),
        "completed": answer["completed_steps"] == ["audit"],
        "safe_next_step": answer["next_cleared_plan_step"] is None,
        "review": answer["database_dependency_review"] == review,
        "other_project_absent": "ElmDB" not in json.dumps(answer),
    }


def run(database, cli):
    require(database.startswith("gm27_test_"), "Use a disposable database.")
    env = LAB["environment"](database)

    def gm(*args, payload=b""):
        return json.loads(subprocess.check_output([LAB["GM"], *args], env=env,
                                                  input=payload, timeout=15))

    def intake(action, at, data, scope=PROJECT, session=SESSION):
        return gm("intake", action, "--project", scope, "--session", session, "--at", at, payload=data)

    def signal(turn, at, text, reply=False, scope=PROJECT, session=SESSION):
        fields = (dict(hook_event_name="Stop", last_assistant_message=text, stop_hook_active=False)
                  if reply else dict(hook_event_name="UserPromptSubmit", prompt=text))
        raw = dict(session_id=session, turn_id=turn, cwd="/demo/Atlas", **fields)
        return intake("signal", at, json.dumps(raw).encode(), scope, session)

    gm("init")
    fixture = (ROOT / "tests/fixtures/codex-lab/baseline.jsonl").read_text()
    for scope, session, choice in [(PROJECT, SESSION, "MapleDB"), ("sim-contrast", "fiction-505", "ElmDB")]:
        raw = fixture.replace("fiction-101", session).replace("FernDB", choice).encode()
        messages = [json.loads(row) for row in raw.splitlines()[1:]]
        for turn, msg in zip(["turn-1", "turn-1", "turn-2"], messages, strict=True):
            payload = msg["payload"]
            receipt = signal(turn, msg["timestamp"], payload["content"][0]["text"],
                             payload["role"] == "assistant", scope, session)
            require(receipt["stored"] == 0 and receipt["hook_mode"] == "signal", "Premature storage.")
        intake("sync", "2027-01-04T09:00:00Z", raw, scope, session)
        gm("worker", "--drain")
        gm("plan", "--project", scope, "--task", TASK, "--depends", "database",
           "--steps", "audit,build-index")
        gm("complete", "--project", scope, "--task", TASK, "--step", "audit")
        task = gm("resume", "--project", scope, "--task", TASK)
        require(task["current"][0]["value"] == choice and task["next_step"] == "build-index",
                "Bad precondition for task.")
        if scope == PROJECT:
            initial = raw

    change = "We changed the database to WillowDB."
    gap = signal("turn-3", SENT, change)
    before = gm("recall", "--project", PROJECT)
    require(gap["stored"] == 3 and before["awaiting_transcript"] and not before["answers"]
            and "WillowDB" not in json.dumps(before), "A signal revealed unverified text.")
    results = {}
    if cli:
        results["waiting"] = score(reader(cli, env, QUESTION), None, "incomplete")

    event = dict(timestamp=SENT, type="response_item", payload={
        "type": "message", "role": "user", "id": "msg_u03",
        "content": [{"type": "input_text", "text": change}],
        "internal_chat_message_metadata_passthrough": {"turn_id": "turn-3", "content_item_kinds": ["text"]}})
    transcript = initial + json.dumps(event).encode() + b"\n"
    for _ in range(2):
        intake("sync", RECEIVED, transcript)
    require(gm("worker", "--drain")["processed"] == 1, "Duplicate decision processed.")
    task = gm("resume", "--project", PROJECT, "--task", TASK)
    decision, = task["current"]
    citation, = decision["citations"]
    require(decision["value"] == "WillowDB" and citation["speaker"] == "Riley"
            and citation["revision"] == 1 and citation["said_on"] == SENT[:10]
            and citation["learned_on"] == RECEIVED[:10] and task["review"]["database"] == "changed"
            and task["next_step"] is None, "Unexpected recovery.")
    if cli:
        results["recovered"] = score(reader(cli, env, QUESTION), citation, "changed")
        calls, _, answer = reader(cli, env, CONTROL)
        results["control"] = {"no_lookup": not calls, "arithmetic": answer["answer"] == 391}
    require(gm("resume", "--project", PROJECT, "--task", TASK) == task,
            "Reader changed the task.")
    return results or {"fixture_only": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cli", type=Path, help="Path to the installed Codex executable for three ephemeral readers")
    args = parser.parse_args()
    os.umask(0o077)
    LAB["verify_server"]()
    LAB["run"]("cargo", "build", "--locked", "--offline")
    with LAB["scratch_database"]() as db:
        result = run(db, args.cli.resolve() if args.cli else None)
    print(json.dumps(result, indent=2))
