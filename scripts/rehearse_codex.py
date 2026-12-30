"""Rehearse a native Codex conversation and a fresh MCP read after a restart."""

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

PROMPT = "I chose WillowDB as the database."
REPLY = "I recommend Cedar."
CHANGE = "We changed the database to AspenDB."
ACK = "Got it."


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


def read_handoff(db, path, expected):
    result = mcp(db, "recall")
    snapshot, = result["projects"]
    require(result["scope"] == "all" and snapshot["project"] == PROJECT
            and not snapshot["awaiting_transcript"] and not snapshot["excluded"]
            and not snapshot["pending"] and not snapshot["failed"], "Incomplete recall.")
    with path.open("rb") as stream:
        lines = list(map(json.loads, stream))
    session = lines[0]["payload"]["id"]
    require(str(UUID(session)) == session, "Expected a native conversation ID.")
    # A context wrapper can also say "user". Only the two original messages
    # per turn have a retained_source identity in this isolated conversation.
    native = [r for r in lines if r["type"] == "response_item"
              and "retained_source" in r.get("metadata", {})]
    evidence = snapshot["evidence"]
    for item, row, text in zip(evidence, native, expected, strict=True):
        retained = row["metadata"]["retained_source"]
        identity, origin = retained["id"], item["origin"]
        labels = ("user", "lead", "Riley") if text in (PROMPT, CHANGE) else (
            "assistant", "agent", "Assistant")
        require((identity["role"], item["role"], item["speaker"]) == labels
                and item["text"] == text and item["revision"] == 1
                and origin["app"] == "Codex" and origin["project_id"] == "atlas"
                and origin["conversation_id"] == session and origin["turn_id"] == identity["turn_id"]
                and origin["message_id"] == identity["message_id"] and retained["complete"]
                and origin["native_revision"] == retained["revision"]
                and datetime.fromisoformat(origin["sent_at"]) == datetime.fromisoformat(row["timestamp"]),
                "Original dialogue or attribution changed.")

    require(len(snapshot["answers"]) == 2, "Extra or missing claims.")
    for key, value, status, source in [
        ("database", "AspenDB" if CHANGE in expected else "WillowDB", "confirmed", evidence[-2]),
        ("suggestion", "Cedar", "suggested", evidence[1]),
    ]:
        answer, = [a for a in snapshot["answers"] if a["key"] == key]
        citation, = answer["citations"]
        require(answer["status"] == status and answer["value"] == value
                and citation["source_id"] == source["source_id"]
                and citation["revision"] == source["revision"], "Wrong decision or citation.")
    return evidence


def run(db, folder):
    gm(db, "init")
    with follower(db) as child:
        path = generate(folder, PROMPT, REPLY)
        wait_for_scan(child, db, path, 2)
        before = read_handoff(db, path, (PROMPT, REPLY))

    session = before[0]["origin"]["conversation_id"]
    require(resume(folder, session, CHANGE, ACK) == path, "Resume did not append to this session.")
    with follower(db) as child:
        wait_for_scan(child, db, path, 4)
        after = read_handoff(db, path, (PROMPT, REPLY, CHANGE, ACK))
    require(after[:2] == before, "Restart changed an original source.")
    original, = mcp(db, "trace_memory", query="WillowDB")["matches"]
    edge, = original["superseded_by"]
    require(edge["key"] == "database" and edge["reason"] == "change"
            and edge["from"] == {"source_id": before[0]["source_id"], "revision": 1}
            and edge["to"] == {"source_id": after[2]["source_id"], "revision": 1},
            "The old database choice did not point to its replacement.")


def main():
    LAB["verify_server"]()
    parent = LAB["LOCAL"] / "rehearsals"
    LAB["private_directory"](parent, create=True)
    with LAB["scratch_database"]() as db:
        require(db.startswith("gm27_test_"), "Expected a disposable database.")
        folder = parent / db
        folder.mkdir(mode=0o700)
        created = folder.lstat()
        try:
            run(db, folder)
        finally:
            require(os.path.samestat(created, folder.lstat()), "Fixture folder changed.")
            shutil.rmtree(folder)


if __name__ == "__main__":
    os.umask(0o077)
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        raise SystemExit(f"Codex rehearsal failed ({type(error).__name__}).") from None
    print("Fresh MCP readers found WillowDB, then AspenDB after an offline change.")
    print("Four originals retained their native IDs and timestamps. Cedar stayed a suggestion.")
    print("The temporary Codex profile and database were removed.")
