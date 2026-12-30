"""Rehearse a fictional Codex handoff interrupted halfway through a decision."""

import json
import os
import runpy
import subprocess
import tempfile
from pathlib import Path

LAB = runpy.run_path(str(Path(__file__).resolve().with_name("lab")))
require = LAB["require"]
PROJECT, SESSION = "sim-atlas", "fiction-101"
TASK = ("--project", PROJECT, "--task", "T17")
SENT = "2027-01-06T10:00:00Z"
RECEIVED = "2027-01-07T12:00:00Z"


def invoke(database, *args, payload=b""):
    require(database.startswith("gm27_test_"), "Expected a disposable database.")
    return subprocess.check_output(
        [LAB["GM"], *args], env=LAB["environment"](database), input=payload, timeout=15
    )


def gm(database, *args, payload=b""):
    return json.loads(invoke(database, *args, payload=payload))


def intake(database, action, *options, payload=b""):
    return gm(database, "intake", action, "--project", PROJECT, "--session", SESSION,
              *options, payload=payload)


def record(**fields):
    return (json.dumps(fields, ensure_ascii=False) + "\n").encode()


def stored_turn(database, forgotten):
    """Inspect the original prompt and final reply outside the ordinary reader."""
    require(database.startswith("gm27_test_"), "Expected a disposable database.")
    rows = LAB["query"](f"""
        SELECT json_build_array(i.state, o.forgotten_at IS NOT NULL, o.revoked_at IS NOT NULL,
                                json_build_object('source', s, 'speaker', o.speaker,
                                                  'role', o.role, 'origin', l.location))
        FROM gm.intake_slots i
        JOIN gm.sources s ON s.source_id=i.source_id AND s.project='{PROJECT}'
        JOIN gm.origins o ON (o.project,o.source_id)=(s.project,s.source_id)
        JOIN gm.locations l ON (l.project,l.source_id)=(s.project,s.source_id)
                            AND l.revision IS NULL
        WHERE i.session_id='{SESSION}' AND i.turn_id='turn-1'
        ORDER BY s.source_id, s.revision
    """, database)
    items = list(map(json.loads, rows.splitlines()))
    state = "forgotten" if forgotten else "stored"
    require(len(items) == 2 and all(row[:3] == [state, forgotten, False] for row in items),
            "A turn was erased, revoked or only partly marked forgotten.")
    return [row[3] for row in items]


def read(database, *calls, project=None, hidden=()):
    """Start a fresh read-only MCP process. Omit project for all permitted work."""
    frames = (
        record(jsonrpc="2.0", id=1, method="initialize", params={
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "rehearsal", "version": "1"}})
        + record(jsonrpc="2.0", method="notifications/initialized")
    )
    for index, (tool, arguments) in enumerate(calls, start=2):
        frames += record(jsonrpc="2.0", id=index, method="tools/call",
                         params={"name": tool, "arguments": arguments})
    scope = ("--project", project) if project else ()
    raw = invoke(database, "mcp", *scope, payload=frames)
    replies = list(map(json.loads, raw.splitlines()))
    require([r["id"] for r in replies] == list(range(1, len(calls) + 2))
            and all("result" in r and not r["result"].get("isError") for r in replies),
            "Incomplete or failed MCP exchange.")
    if hidden:
        require(b"Cedar" not in raw and all(source.encode() not in raw for source in hidden),
                "Forgotten dialogue returned through search, citation lookup or handoff.")
    return [json.loads(r["result"]["content"][0]["text"]) for r in replies[1:]]


def check_task(database, review, choice=None, hidden=()):
    selectors = [{"query": "Cedar"}] + [{"source_id": s} for s in hidden] if hidden else []
    task, *reads = read(database, ("resume_task", {"task_id": "T17"}),
                        *(("recall", s) for s in selectors), project=PROJECT, hidden=hidden)
    require(all(r["evidence"] == [] for r in reads), "Forgotten evidence returned.")
    require(task["project"] == PROJECT and task["task_id"] == "T17"
            and task["completed"] == ["inventory"] and task["remaining"] == ["prepare-schema"],
            "Completed work or project scope changed.")
    require(task["review"] == {"database": review}, "Unexpected dependency review.")
    expected_step = "prepare-schema" if review == "unchanged" else None
    require(task["next_step"] == expected_step, "Unexpected next step.")
    if choice is None:
        require(task["current"] == [], "An unfinished decision was exposed.")
    else:
        answer, = task["current"]
        citation, = answer["citations"]
        require(answer["status"] == "confirmed" and answer["value"] == choice
                and citation["speaker"] == "Riley" and citation["revision"] == 1,
                "Bad choice or citation.")
        if review == "changed":
            require(citation["said_on"] == SENT[:10] and citation["learned_on"] == RECEIVED[:10],
                    "The change and receipt dates were confused.")
    print(f"T17   {review:<11} {choice or 'unsettled':<12} inventory complete, "
          f"{expected_step or 'hold schema work'}")
    return task


def follow_replacement(database, paused, evidence):
    """The fictional operator reviews the exact two originals before changing the plan."""
    originals = {(e["source_id"], e["revision"]): e for e in evidence}
    planned, = paused["planned_sources"]["database"]
    current, = paused["current"][0]["citations"]
    for ref, name in [(planned, "FernDB"), (current, "JuniperDB")]:
        source = originals[ref["source_id"], ref["revision"]]
        require(source["speaker"] == "Riley" and source["role"] == "lead" and name in source["text"],
                "The cited originals do not support this replacement.")
    successor = ("--project", PROJECT, "--task", "T18")
    gm(database, "plan", *successor, "--supersedes", "T17", "--depends", "database",
       "--steps", "prepare-schema")

    # The reader starts with only the old ID and follows the returned link.
    old, work = read(database, ("resume_task", {"task_id": "T17"}), ("review_work", {}))
    require(old["state"] == "superseded" and old["next_step"] is None
            and old["completed"] == ["inventory"] and old["superseded_by"] == "T18",
            "The original handoff lost progress or still offers work.")
    target = {"project": old["project"], "task_id": old["superseded_by"]}
    require([(t["project"], t["task_id"]) for t in work["tasks"]] == [(PROJECT, "T18")]
            and not work.get("next_cursor"), "Unfinished work did not lead to T18 alone.")
    new, = read(database, ("resume_task", target))
    require(new["project"] == PROJECT and new["task_id"] == "T18" and new["supersedes"] == "T17"
            and new["state"] == "ready" and new["next_step"] == "prepare-schema"
            and new["current"] == paused["current"], "Successor lost the reviewed change.")
    print("T17   superseded  inventory stays complete. T18 offers prepare-schema using JuniperDB.")

    receipts = [gm(database, "complete", *successor, "--step", new["next_step"])["recorded"]
                for _ in range(2)]
    done, remaining = read(database, ("resume_task", target), ("review_work", {}))
    require(receipts == [True, False] and done["state"] == "complete"
            and done["completed"] == ["prepare-schema"] and not remaining["tasks"],
            "Unexpected completion or retry.")
    print("T18   complete    one local receipt after retry. No unfinished work.")


def verify_preservation(database):
    """The database itself must retain an original, a link and its audit trail after restore."""
    require(database.startswith("gm27_test_"), "Expected a disposable database.")
    # This runs only in a restored fictional copy, inside a rolled-back transaction.
    # A foreign key alone cannot protect a leaf record or an in-place rewrite.
    LAB["query"]("""
        BEGIN;
        DO $check$
        BEGIN
            IF NOT EXISTS (SELECT FROM gm.claim_links)
               OR NOT EXISTS (SELECT FROM gm.memory_events) THEN
                RAISE EXCEPTION 'Expected a replacement and a visibility event';
            END IF;
            BEGIN
                UPDATE gm.sources SET body='Overwritten' WHERE project='sim-atlas';
                RAISE EXCEPTION 'An accepted original could be rewritten';
            EXCEPTION WHEN check_violation THEN NULL;
            END;
            BEGIN
                DELETE FROM gm.claim_links;
                RAISE EXCEPTION 'A replacement link could be removed';
            EXCEPTION WHEN check_violation THEN NULL;
            END;
            BEGIN
                TRUNCATE gm.memory_events;
                RAISE EXCEPTION 'Visibility history could be erased';
            EXCEPTION WHEN check_violation THEN NULL;
            END;
        END $check$;
        ROLLBACK;
    """, database)


def run(first, restored):
    original = (LAB["ROOT"] / "tests/fixtures/codex-lab/baseline.jsonl").read_bytes()
    change = record(timestamp=SENT, type="response_item", payload={
        "type": "message", "id": "msg_u03", "role": "user",
        "content": [{"type": "input_text", "text": "We changed the database to JuniperDB."}],
        "internal_chat_message_metadata_passthrough": {
            "turn_id": "turn-3", "content_item_kinds": ["text"]}})
    transcript = original + change
    gm(first, "init")
    intake(first, "sync", "--at", "2027-01-04T12:00:00Z", payload=original)
    gm(first, "worker", "--drain")
    gm(first, "plan", *TASK, "--depends", "database", "--steps", "inventory,prepare-schema")
    gm(first, "complete", *TASK, "--step", "inventory")
    check_task(first, "unchanged", "FernDB")

    # Hiding a turn must preserve both originals with their source addresses.
    saved = stored_turn(first, forgotten=False)
    sources = {r["origin"]["message_id"]: r["source"]["source_id"] for r in saved}
    require(set(sources) == {"msg_u01", "msg_a01"} and
            all("Cedar" in r["source"]["body"] for r in saved), "Missing original dialogue.")
    intake(first, "forget", "--source-id", sources["msg_u01"])
    require(stored_turn(first, forgotten=True) == saved, "Forgetting modified an original.")
    interrupt = record(hook_event_name="Interrupt", session_id=SESSION,
                       turn_id="turn-3", cwd="/demo/Atlas")
    intake(first, "hook", "--at", SENT, "--hook-output", payload=interrupt)
    cut = transcript.index(b"JuniperDB") + 4
    state = intake(first, "sync", "--at", SENT, payload=transcript[:cut])
    require(state["partial"] and state["offset"] == len(original), "Wrong restart position.")
    check_task(first, "incomplete")

    with tempfile.TemporaryFile(dir=LAB["LOCAL"]) as archive:
        LAB["pg"]("pg_dump", "-w", "-Fc", "-d", first, database=first, stdout=archive)
        archive.seek(0)
        LAB["pg"]("pg_restore", "-w", "--exit-on-error", "-d", restored,
                  database=restored, stdin=archive)
    before = LAB["fingerprint"](first)
    require(before == LAB["fingerprint"](restored) and
            LAB["sequence_state"](first) == LAB["sequence_state"](restored), "Restored data differs.")
    print(f"Restored {len(before)} matching relations with a partial message.")
    gm(restored, "init")
    require(intake(restored, "status") == state, "Restart changed the cursor or exclusions.")
    check_task(restored, "incomplete", hidden=sources.values())
    for _ in range(2):
        receipt = intake(restored, "sync", "--at", RECEIVED, payload=transcript)
        require(receipt["stored"] == 2 and receipt["forgotten"] == 2 and not receipt["partial"],
                "Replay duplicated or resurrected a source.")
    pending = gm(restored, "recall", "--project", PROJECT)
    require(pending["pending"] == 1 and not pending["answers"] and not pending["summary"],
            "Expected one pending message and no settled answer after two deliveries.")
    check_task(restored, "processing")
    require(gm(restored, "worker", "--drain")["processed"] == 1, "Expected one recovered source.")
    require(stored_turn(restored, forgotten=True) == saved,
            "Restore or replay modified a forgotten original.")
    paused = check_task(restored, "changed", "JuniperDB", hidden=sources.values())
    recall = gm(restored, "recall", "--project", PROJECT)
    require(gm(restored, "recall")["projects"] == [recall] and
            "Cedar" not in json.dumps(recall) and len(recall["evidence"]) == 2,
            "A forgotten conversation returned.")
    historical = gm(restored, "recall", "--project", PROJECT, "--known-by", SENT[:10])
    require("Cedar" not in json.dumps(historical) and "JuniperDB" not in json.dumps(historical)
            and any(a["key"] == "database" and a["value"] == "FernDB"
                    for a in historical["answers"]), "Historical recall exposed hidden evidence.")
    require(not gm(restored, "complete", *TASK, "--step", "inventory")["recorded"],
            "Completed work was repeated.")
    follow_replacement(restored, paused, recall["evidence"])
    verify_preservation(restored)


if __name__ == "__main__":
    os.umask(0o077)
    LAB["verify_server"]()
    LAB["run"]("cargo", "build", "--locked")
    with LAB["scratch_database"]() as first, LAB["scratch_database"]() as restored:
        run(first, restored)
    print("One change recovered after two deliveries. Both forgotten originals survived outside ordinary recall.")
    print("Passed. Both temporary databases were removed.")
