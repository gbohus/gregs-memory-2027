"""Rehearse native Codex decisions across a restart and within one turn."""

from contextlib import contextmanager
from datetime import datetime
import json
import os
import shutil
import subprocess
import time
from uuid import UUID

from codex_fixture import generate, resume
from rehearse import LAB, PROJECT, gm, invoke, record, require
from steer_fixture import generate_steered

PROMPT = "I chose WillowDB as the database."
REPLY = "I recommend Cedar."
CHANGE = "We changed the database to AspenDB."
ACK = "Got it."
STEERED = ("I chose GraniteDB as the database.",
           "We changed the database to NorthDB.", "Acknowledged.")


@contextmanager
def follower(db):
    with subprocess.Popen([LAB["GM"], "follow-fixtures"], env=LAB["environment"](db),
                          stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                          stderr=subprocess.DEVNULL) as child:
        try:
            yield child
        finally:
            child.terminate()
            try:
                child.wait(timeout=3)
            except subprocess.TimeoutExpired:
                child.kill()


def wait_for_scan(child, db, path, count):
    # A reader can see the same old answer even if the second process never
    # scanned the file. Require the cursor to reach the new end of file.
    size = path.stat().st_size
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        require(child.poll() is None, "Fixture reader exited.")
        progress = LAB["query"]("""
            SELECT json_build_array(cursor_bytes, partial,
                (SELECT count(*) FROM gm.sources),
                (SELECT count(*) FROM gm.sources WHERE state='ready'),
                (SELECT count(*) FROM gm.requests))
            FROM gm.intake_sessions
        """, db, timeout=5).splitlines()
        if len(progress) == 1 and json.loads(progress[0]) == [size, False, count, count, count]:
            return
        time.sleep(0.1)
    raise TimeoutError("Incomplete scan.")


def mcp(db, tool, **arguments):
    frames = (
        record(jsonrpc="2.0", id=1, method="initialize", params={
            "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": {"name": "codex-rehearsal", "version": "1"}})
        + record(jsonrpc="2.0", method="notifications/initialized")
        + record(jsonrpc="2.0", id=2, method="tools/call",
                 params={"name": tool, "arguments": arguments})
    )
    _, response = map(json.loads, invoke(db, "mcp", payload=frames).splitlines())
    require(response["id"] == 2 and not response["result"]["isError"], "MCP read failed.")
    return json.loads(response["result"]["content"][0]["text"])


def read_handoff(db, path, expected, choice):
    result = mcp(db, "recall")
    snapshot, = result["projects"]
    require(result["scope"] == "all" and snapshot["project"] == PROJECT
            and not snapshot["awaiting_transcript"] and not snapshot["excluded"]
            and not snapshot["pending"] and not snapshot["failed"], "Incomplete recall.")
    with path.open("rb") as stream:
        lines = list(map(json.loads, stream))
    session = lines[0]["payload"]["id"]
    require(str(UUID(session)) == session, "Expected a native conversation ID.")
    # A context wrapper can also say "user". Compare against native identities.
    native = [r for r in lines if r["type"] == "response_item"
              and "retained_source" in r.get("metadata", {})]
    evidence = snapshot["evidence"]
    for item, row, text in zip(evidence, native, expected, strict=True):
        retained = row["metadata"]["retained_source"]
        identity, origin = retained["id"], item["origin"]
        labels = (("user", "lead", "Riley") if text in (PROMPT, CHANGE, *STEERED[:2])
                  else ("assistant", "agent", "Assistant"))
        require((identity["role"], item["role"], item["speaker"]) == labels
                and item["text"] == text and item["revision"] == 1
                and origin["app"] == "Codex" and origin["project_id"] == "atlas"
                and origin["conversation_id"] == session and origin["turn_id"] == identity["turn_id"]
                and origin["message_id"] == identity["message_id"] and retained["complete"]
                and origin["native_revision"] == retained["revision"]
                and datetime.fromisoformat(origin["sent_at"]) == datetime.fromisoformat(row["timestamp"]),
                "Original dialogue or attribution changed.")

    checks = [("database", choice, "confirmed", evidence[-2])]
    if REPLY in expected:
        checks.append(("suggestion", "Cedar", "suggested", evidence[1]))
    require(len(snapshot["answers"]) == len(checks), "Extra or missing claims.")
    for key, value, status, source in checks:
        answer, = [a for a in snapshot["answers"] if a["key"] == key]
        citation, = answer["citations"]
        require(answer["status"] == status and answer["value"] == value
                and citation["source_id"] == source["source_id"]
                and citation["revision"] == source["revision"], "Wrong decision or citation.")
    return evidence


def check_change(db, query, earlier, later):
    original, = mcp(db, "trace_memory", query=query)["matches"]
    edge, = original["superseded_by"]
    require(edge["key"] == "database" and edge["reason"] == "change"
            and edge["from"] == {"source_id": earlier["source_id"], "revision": 1}
            and edge["to"] == {"source_id": later["source_id"], "revision": 1},
            "The old database choice did not point to its replacement.")


def run(db, folder):
    with follower(db) as child:
        path = generate(folder, PROMPT, REPLY)
        wait_for_scan(child, db, path, 2)
        before = read_handoff(db, path, (PROMPT, REPLY), "WillowDB")

    session = before[0]["origin"]["conversation_id"]
    require(resume(folder, session, CHANGE, ACK) == path, "Resume did not append to this session.")
    with follower(db) as child:
        wait_for_scan(child, db, path, 4)
        after = read_handoff(db, path, (PROMPT, REPLY, CHANGE, ACK), "AspenDB")
    require(after[:2] == before, "Restart changed an original source.")
    check_change(db, "WillowDB", before[0], after[2])


def steered(db, folder):
    with follower(db) as child:
        path = generate_steered(folder, *STEERED)
        wait_for_scan(child, db, path, 3)
        items = read_handoff(db, path, STEERED, "NorthDB")
    require(len({e["origin"]["turn_id"] for e in items}) == 1
            and len({e["origin"]["message_id"] for e in items}) == 3
            and len({e["source_id"] for e in items}) == 3, "Lost a message in one turn.")
    check_change(db, "GraniteDB", items[0], items[1])

    # Forget via the follow-up. An inert append proves the restarted process
    # saw the file while the original, follow-up and answer were all parked.
    gm(db, "forget", "--project", PROJECT, "--source-id", items[1]["source_id"])
    with path.open("ab") as stream:
        stream.write(record(timestamp=items[-1]["origin"]["sent_at"], type="event_msg",
                            payload={"type": "token_count"}))
    with follower(db) as child:
        wait_for_scan(child, db, path, 3)
        hidden = mcp(db, "recall", project=PROJECT)
        require(not hidden["evidence"] and not hidden["answers"] and not hidden["summary"],
                "Replay revived a forgotten turn.")
    gm(db, "restore", "--project", PROJECT, "--source-id", items[2]["source_id"])
    require(read_handoff(db, path, STEERED, "NorthDB") == items, "Turn restoration lost history.")


def filtered_followup(db, folder):
    path = generate_steered(folder, STEERED[0], STEERED[1] + " Password: fictional-only-gm27",
                            "I recommend MeadowDB.")
    # Replay the native bytes at two message boundaries. Only the second
    # prompt arrives while the turn is forgotten.
    lines = path.read_bytes().splitlines(keepends=True)
    first, second, _ = [i for i, line in enumerate(lines, 1)
                        if (row := json.loads(line))["type"] == "response_item"
                        and "retained_source" in row.get("metadata", {})]
    path.write_bytes(b"".join(lines[:first]))
    with follower(db) as child, path.open("ab", buffering=0) as stream:
        wait_for_scan(child, db, path, 1)
        before = mcp(db, "recall", project=PROJECT)
        original, = before["evidence"]
        require(original["text"] == STEERED[0] and before["answers"][0]["status"] == "confirmed",
                "Initial choice was missing.")
        source = ("--project", PROJECT, "--source-id", original["source_id"])
        require(gm(db, "forget", *source)["changed"], "Could not park the initial choice.")
        stream.write(b"".join(lines[first:second]))
        wait_for_scan(child, db, path, 1)
        require(gm(db, "restore", *source)["changed"], "Could not restore the original.")
        restored = mcp(db, "recall", project=PROJECT)
        stream.write(b"".join(lines[second:]))
        wait_for_scan(child, db, path, 1)
        for snapshot in (restored, mcp(db, "recall", project=PROJECT)):
            require(snapshot["excluded"] and snapshot["evidence"] == [original]
                    and not snapshot["answers"] and not snapshot["summary"],
                    "Restoring an incomplete turn exposed a reply or endorsed a stale choice.")


def exercise(trial):
    LAB["verify_server"]()
    parent = LAB["LOCAL"] / "rehearsals"
    LAB["private_directory"](parent, create=True)
    with LAB["scratch_database"]() as db:
        require(db.startswith("gm27_test_"), "Expected a disposable database.")
        folder = parent / db
        folder.mkdir(mode=0o700)
        created = folder.lstat()
        try:
            gm(db, "init")
            trial(db, folder)
        finally:
            require(os.path.samestat(created, folder.lstat()), "Fixture folder changed.")
            shutil.rmtree(folder)


if __name__ == "__main__":
    os.umask(0o077)
    try:
        exercise(run)
        exercise(steered)
        exercise(filtered_followup)
    except (Exception, KeyboardInterrupt) as error:
        raise SystemExit(f"Codex rehearsal failed ({type(error).__name__}).") from None
    print("Fresh MCP readers found WillowDB, then AspenDB after an offline change.")
    print("Four originals retained their native IDs and timestamps. Cedar stayed a suggestion.")
    print("A same-turn change kept both user messages and the reply together through forgetting.")
    print("A filtered follow-up left the restored original intact without a decision or reply.")
    print("Temporary Codex profiles and databases were removed.")
