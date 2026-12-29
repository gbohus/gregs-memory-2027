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


def check_task(database, review, choice=None, hidden=()):
    """Start a new scripted MCP reader for each check. No AI client is required."""
    frames = (
        record(jsonrpc="2.0", id=1, method="initialize", params={
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "rehearsal", "version": "1"}})
        + record(jsonrpc="2.0", method="notifications/initialized")
        + record(jsonrpc="2.0", id=2, method="tools/call",
                 params={"name": "resume_task", "arguments": {"task_id": "T17"}})
    )
    selectors = [{"query": "Cedar"}] + [{"source_id": s} for s in hidden] if hidden else []
    for index, selector in enumerate(selectors, start=3):
        frames += record(jsonrpc="2.0", id=index, method="tools/call",
                         params={"name": "recall", "arguments": selector})
    raw = invoke(database, "mcp", "--project", PROJECT, payload=frames)
    init, response, *reads = map(json.loads, raw.splitlines())
    if hidden:
        require(len(reads) == len(selectors)
                and all(not r["result"]["isError"] and
                        json.loads(r["result"]["content"][0]["text"])["evidence"] == []
                        for r in reads)
                and b"Cedar" not in raw and all(source.encode() not in raw for source in hidden),
                "Forgotten dialogue returned through search, citation lookup or handoff.")
    require(init["id"] == 1 and response["id"] == 2 and not response["result"]["isError"],
            "The fresh reader could not load T17.")
    task = json.loads(response["result"]["content"][0]["text"])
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
    check_task(restored, "changed", "JuniperDB", hidden=sources.values())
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
    verify_preservation(restored)


if __name__ == "__main__":
    os.umask(0o077)
    LAB["verify_server"]()
    LAB["run"]("cargo", "build", "--locked")
    with LAB["scratch_database"]() as first, LAB["scratch_database"]() as restored:
        run(first, restored)
    print("One change recovered after two deliveries. Both forgotten originals survived outside ordinary recall.")
    print("Passed. Both temporary databases were removed.")
