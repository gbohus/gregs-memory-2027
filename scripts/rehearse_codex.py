"""Rehearse native Codex decisions across restarts, follow-ups and projects."""

from contextlib import contextmanager
from datetime import datetime
import json
import os
import shutil
import subprocess
import time
from uuid import UUID

from codex_fixture import generate, generate_origins, resume
from rehearse import LAB, PROJECT, gm, invoke, record, require
from steer_fixture import generate_fork, generate_reverted, generate_steered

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


def wait_for_scan(child, db, paths, count, *, partial=False):
    # A reader can see the same old answer even if the second process never
    # scanned the file. Require the cursor to reach the new end of file.
    if not isinstance(paths, list):
        paths = [paths]
    # A reverted rollout has a second UUID after an underscore. The first
    # UUID still identifies the conversation whose checkpoint must advance.
    files = {f"fiction-exec-{p.stem.partition('_')[0][-36:]}": p for p in paths}
    require(len(files) == len(paths), "Expected a distinct session for each transcript.")
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        require(child.poll() is None, "Fixture reader exited.")
        progress = LAB["query"]("""
            SELECT json_build_array(json_object_agg(session_id, cursor_bytes), bool_or(partial),
                (SELECT count(*) FROM gm.sources),
                (SELECT count(*) FROM gm.sources WHERE state='ready'),
                (SELECT count(*) FROM gm.requests))
            FROM gm.intake_sessions
        """, db, timeout=5)
        ends = {key: path.stat().st_size for key, path in files.items()}
        if json.loads(progress) == [ends, partial, count, count, count]:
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


def read_handoff(db, path, expected, choice, *, decision_at=0):
    result = mcp(db, "recall")
    snapshot, = result["projects"]
    require(result["scope"] == "all" and snapshot["project"] == PROJECT, "Wrong scope.")
    return check_handoff(snapshot, path, expected, choice, "Atlas", "atlas", decision_at=decision_at)


def originals(paths):
    # A context wrapper can also say "user". Compare against native identities.
    for path in paths if isinstance(paths, list) else [paths]:
        with path.open("rb") as stream:
            session = json.loads(stream.readline())["payload"]["id"]
            require(str(UUID(session)) == session, "Expected a native conversation ID.")
            for row in map(json.loads, stream):
                if row["type"] == "response_item" and "retained_source" in row.get("metadata", {}):
                    yield session, row


def check_handoff(snapshot, path, expected, choice, project, project_id, *, decision_at=0):
    require(not snapshot["awaiting_transcript"] and not snapshot["excluded"]
            and not snapshot["pending"] and not snapshot["failed"], "Incomplete recall.")
    evidence = snapshot["evidence"]
    for item, (session, row), text in zip(evidence, originals(path), expected, strict=True):
        retained = row["metadata"]["retained_source"]
        identity, origin = retained["id"], item["origin"]
        labels = (("assistant", "agent", "Assistant") if text in (REPLY, ACK, STEERED[-1])
                  else ("user", "lead", "Riley"))
        require((identity["role"], item["role"], item["speaker"]) == labels
                and item["text"] == text and item["revision"] == 1
                and item["project"] == snapshot["project"] and origin["app"] == "Codex"
                and origin["project"] == project and origin["project_id"] == project_id
                and origin["conversation_id"] == session and origin["turn_id"] == identity["turn_id"]
                and origin["message_id"] == identity["message_id"] and retained["complete"]
                and origin["native_revision"] == retained["revision"]
                and datetime.fromisoformat(origin["sent_at"]) == datetime.fromisoformat(row["timestamp"]),
                "Original dialogue or attribution changed.")

    # A rejected starting point and a later decision can name the same
    # technology. The scenario determines which message must be cited.
    decision = evidence[decision_at]
    require(choice in decision["text"] and decision["role"] == "lead", "Unexpected deciding passage.")
    checks = [("database", choice, "confirmed", decision)]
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


def check_change(db, query, earlier, later, *, reason="change"):
    original, = mcp(db, "trace_memory", query=query)["matches"]
    edge, = original["superseded_by"]
    require(edge["key"] == "database" and edge["reason"] == reason
            and edge["from"] == {"source_id": earlier["source_id"], "revision": 1}
            and edge["to"] == {"source_id": later["source_id"], "revision": 1},
            "The old database choice did not point to its replacement.")
    return edge


def run(db, folder):
    with follower(db) as child:
        path = generate(folder, PROMPT, REPLY)
        wait_for_scan(child, db, path, 2)
        before = read_handoff(db, path, (PROMPT, REPLY), "WillowDB")

    session = before[0]["origin"]["conversation_id"]
    require(resume(folder, session, CHANGE, ACK) == path, "Resume did not append to this session.")
    with follower(db) as child:
        wait_for_scan(child, db, path, 4)
        after = read_handoff(db, path, (PROMPT, REPLY, CHANGE, ACK), "AspenDB", decision_at=2)
    require(after[:2] == before, "Restart changed an original source.")
    check_change(db, "WillowDB", before[0], after[2])


def append_marker(path, last):
    # The restarted reader must advance its cursor without adding an original.
    with path.open("ab") as stream:
        stream.write(record(timestamp=last["origin"]["sent_at"], type="event_msg",
                            payload={"type": "token_count"}))


def forked(db, folder):
    first = "I chose ElmDB as the database."
    second = "We changed the database to MapleDB."
    third = "We changed the database to BayDB."
    paths = generate_fork(folder, first, second, ACK, grandchild=third)
    with follower(db) as child:
        wait_for_scan(child, db, paths, 6)
        items = read_handoff(db, paths, (first, ACK, second, ACK, third, ACK), "BayDB", decision_at=4)
    require(len({item["source_id"] for item in items}) == 6
            and len({item["origin"]["message_id"] for item in items}) == 6,
            "Fork lost or duplicated an original.")
    check_change(db, "ElmDB", items[0], items[2])
    check_change(db, "MapleDB", items[2], items[4])
    branch = mcp(db, "recall", project=PROJECT, source_id=items[2]["source_id"])
    public = json.dumps(branch)
    require(branch["evidence"] == [items[2]] and items[0]["origin"]["conversation_id"] not in public
            and "native_position" not in public and "end_byte_offset" not in public,
            "Looking up the child exposed private branch metadata.")
    gm(db, "forget", "--project", PROJECT, "--source-id", items[4]["source_id"])
    older = mcp(db, "recall", project=PROJECT)
    require(older["evidence"] == items[:4], "Forgetting the newest fork changed earlier evidence.")
    check_change(db, "ElmDB", items[0], items[2])
    require(not any(a["key"] == "database" and a["status"] == "confirmed" for a in older["answers"]),
            "Forgetting the newest fork revived a superseded database.")


def reconciled_fork(db, folder):
    # A mismatched starting point cannot hide an inherited choice from
    # a later explicit resolution in the same branch.
    first = "I chose PostgreSQL as the database."
    disputed = "We switched from SQLite to MySQL."
    decision = "Actually, use SQLite instead."
    paths = generate_fork(folder, first, disputed, ACK, grandchild=decision)
    with follower(db) as child:
        wait_for_scan(child, db, paths, 6)
        items = read_handoff(db, paths, (first, ACK, disputed, ACK, decision, ACK), "SQLite", decision_at=4)
    check_change(db, "PostgreSQL", items[0], items[4])
    check_change(db, "MySQL", items[2], items[4])


def reverted(db, folder):
    first = "I chose ThornDB as the database."
    replacement = "I chose RoseDB as the database."
    prior = []

    def admit(path):
        with follower(db) as child:
            wait_for_scan(child, db, path, 2)
            prior.extend(read_handoff(db, path, (first, ACK), "ThornDB"))

    def active(path):
        with follower(db) as child:
            wait_for_scan(child, db, path, 4)
            result = mcp(db, "recall")
        require("ThornDB" not in json.dumps(result), "Reverted dialogue leaked into recall.")
        snapshot, = result["projects"]
        return check_handoff(snapshot, path, (replacement, ACK), "RoseDB", "Atlas", "atlas")

    path = generate_reverted(folder, first, replacement, ACK, admit)
    # The index now points at the edit. With that file unavailable the
    # intact original is the only candidate and must never win by default.
    hidden = path.rename(folder / "held-rollout")
    try:
        # No change to the old file, and no watcher to warn the reader.
        # The index alone says this is no longer the active version.
        gap = mcp(db, "recall", project=PROJECT)
        require(gap["awaiting_transcript"] and not gap["answers"] and not gap["summary"],
                "A reader trusted an obsolete file before the watcher restarted.")
        with follower(db) as child:
            old, = (folder / "codex/sessions").glob("*/*/*/rollout-*.jsonl")
            wait_for_scan(child, db, old, 2, partial=True)
            gap = mcp(db, "recall", project=PROJECT)
            require(gap["awaiting_transcript"] and not gap["answers"] and not gap["summary"],
                    "An unavailable edit made the earlier decision current.")
    finally:
        hidden.rename(path)
    current = active(path)
    restore = subprocess.run(
        [LAB["GM"], "restore", "--project", PROJECT, "--source-id", prior[0]["source_id"]],
        env=LAB["environment"](db), stdin=subprocess.DEVNULL, capture_output=True, timeout=5)
    require(restore.returncode == 1 and b"unavailable" in restore.stderr
            and read_handoff(db, path, (replacement, ACK), "RoseDB") == current,
            "Ordinary restore could undo an explicit conversation edit.")

    # With two files for one conversation, the reader must not guess which
    # is current. Only the disposable profile's index moves, with Codex closed.
    index, = (folder / "codex").glob("state_*.sqlite")
    held = index.rename(folder / "held-index")
    try:
        with follower(db) as child:
            wait_for_scan(child, db, path, 4, partial=True)
            gap = mcp(db, "recall", project=PROJECT)
            require(gap["awaiting_transcript"] and not gap["answers"] and not gap["summary"]
                    and "ThornDB" not in json.dumps(gap),
                    "A missing index let the reader act on an uncertain choice.")
    finally:
        held.rename(index)
    require(active(path) == current, "Restoring the index changed the active turn.")
    edge = check_change(db, "ThornDB", prior[0], current[0], reason="revision")
    rose, = mcp(db, "trace_memory", query="RoseDB")["matches"]
    require(rose["supersedes"] == [edge], "Replacement history disagreed on the edited decision.")
    for item in prior:
        old, = mcp(db, "trace_memory", project=PROJECT, source_id=item["source_id"])["matches"]
        require(old["dormant"] and old["reverted"] and old["text"] == item["text"]
                and old["origin"] == item["origin"],
                "Reverting lost or revived an earlier original.")

    # Status and forgetting address a conversation. Neither operation should
    # have to specify its current physical file or change which edit won.
    session = ("--project", PROJECT, "--session", "fiction-exec-" + current[0]["origin"]["conversation_id"])
    status = gm(db, "intake", "status", *session)
    require(not status["partial"], "The completed edit still appears incomplete.")
    gm(db, "intake", "forget", *session, "--source-id", current[0]["source_id"])
    hidden = mcp(db, "recall", project=PROJECT)
    require(not hidden["evidence"] and not hidden["answers"] and not hidden["summary"],
            "Forgetting the active edit revived an earlier decision.")
    gm(db, "restore", "--project", PROJECT, "--source-id", current[0]["source_id"])
    require(active(path) == current, "Restoring an edit changed the active source or its identity.")


def origins(db, folder):
    # The two teams call their projects Atlas. Neither label identifies the other team's work.
    cases = [
        ("Atlas", "atlas", "I chose SpruceDB as the database for Project Atlas.", "SpruceDB"),
        ("Lantern", "lantern", "I chose CedarDB as the database for Project Lantern.", "CedarDB"),
        (None, None, "I chose PlumDB as the database.", "PlumDB"),
        ("Atlas", "atlas-west", "I chose LaurelDB as the database for Project Atlas.", "LaurelDB"),
    ]
    paths = generate_origins(folder, [prompt for _, _, prompt, _ in cases], ACK)
    # Try these bindings before the watcher creates any rows. Otherwise a
    # first writer can claim Lantern for Atlas and lock out the genuine source.
    atlas = (LAB["ROOT"] / "tests/fixtures/codex-lab/baseline.jsonl").read_bytes()
    for group, personal in (("sim-lantern", False), ("sim-atlas-west", False),
                            (f"sim-fiction-exec-{paths[2].stem[-36:]}", False),
                            ("sim-atlas", True)):
        collision = subprocess.run(
            [LAB["GM"], "intake", "sync", "--project", group, "--session", "fiction-101",
             "--at", "2027-01-04T12:00:00Z", *(["--no-project"] if personal else [])],
            env=LAB["environment"](db), timeout=5, capture_output=True,
            input=atlas.replace(b"/demo/Atlas", b"/demo/Personal") if personal else atlas)
        require(collision.returncode == 1, "A synthetic first writer claimed another workspace.")
    with follower(db) as child:
        wait_for_scan(child, db, paths, 8)
        before = mcp(db, "recall")
    groups = {s["project"]: s for s in before["projects"]}
    require(before["scope"] == "all" and len(groups) == len(before["projects"]) == 4,
            "Missing or merged Codex conversations.")
    require(str(folder) not in json.dumps(before), "Recall exposed a private workspace path.")
    for path, (project, project_id, prompt, choice) in zip(paths, cases, strict=True):
        group = f"sim-{project_id}" if project_id else f"sim-fiction-exec-{path.stem[-36:]}"
        items = check_handoff(groups[group], path, (prompt, ACK), choice, project, project_id)
        append_marker(path, items[-1])
    with follower(db) as child:
        wait_for_scan(child, db, paths, 8)
        require(mcp(db, "recall") == before, "Restart changed a decision or its origin.")
    named = mcp(db, "recall", query="Atlas")["projects"]
    require(sorted(s["project"] for s in named) == ["sim-atlas", "sim-atlas-west"],
            "Searching by display name lost or merged an Atlas project.")
    for group in ("sim-atlas", "sim-atlas-west"):
        require(mcp(db, "recall", project=group) == groups[group],
                "An exact Atlas lookup crossed project boundaries.")


def steered(db, folder):
    with follower(db) as child:
        path = generate_steered(folder, *STEERED)
        wait_for_scan(child, db, path, 3)
        items = read_handoff(db, path, STEERED, "NorthDB", decision_at=1)
    require(len({e["origin"]["turn_id"] for e in items}) == 1
            and len({e["origin"]["message_id"] for e in items}) == 3
            and len({e["source_id"] for e in items}) == 3, "Lost a message in one turn.")
    check_change(db, "GraniteDB", items[0], items[1])

    # Forget via the follow-up. An inert append proves the restarted process
    # saw the file while the original, follow-up and answer were all parked.
    gm(db, "forget", "--project", PROJECT, "--source-id", items[1]["source_id"])
    append_marker(path, items[-1])
    with follower(db) as child:
        wait_for_scan(child, db, path, 3)
        hidden = mcp(db, "recall", project=PROJECT)
        require(not hidden["evidence"] and not hidden["answers"] and not hidden["summary"],
                "Replay revived a forgotten turn.")
    gm(db, "restore", "--project", PROJECT, "--source-id", items[2]["source_id"])
    require(read_handoff(db, path, STEERED, "NorthDB", decision_at=1) == items, "Turn restoration lost history.")


def split_followup(path):
    # Let the reader admit the original before replaying the native follow-up.
    lines = path.read_bytes().splitlines(keepends=True)
    first, second, _ = [i for i, line in enumerate(lines, 1)
                        if (row := json.loads(line))["type"] == "response_item"
                        and "retained_source" in row.get("metadata", {})]
    path.write_bytes(b"".join(lines[:first]))
    return b"".join(lines[first:second]), b"".join(lines[second:])


def interrupted(db, folder):
    dialogue = (PROMPT, "Did you get that?", ACK)
    path = generate_steered(folder, *dialogue, interrupt=True)
    followup, answer = split_followup(path)
    with follower(db) as child, path.open("ab", buffering=0) as stream:
        wait_for_scan(child, db, path, 1)
        original, = read_handoff(db, path, (PROMPT,), "WillowDB")
        stream.write(followup + answer)
        wait_for_scan(child, db, path, 3)
        first, second, final = read_handoff(db, path, dialogue, "WillowDB")
    require(first == original and first["origin"]["turn_id"] != second["origin"]["turn_id"]
            == final["origin"]["turn_id"], "Interruption changed the original or its turn.")
    state = gm(db, "intake", "status", "--project", PROJECT,
               "--session", "fiction-exec-" + original["origin"]["conversation_id"])
    require(state["stored"] == 3 and state["interrupted"] == 1
            and not (state["missing"] or state["filtered"] or state["conflicts"]),
            "The interrupted answer left an unresolved or filtered message.")


def filtered_followup(db, folder):
    path = generate_steered(folder, STEERED[0], STEERED[1] + " Password: fictional-only-gm27",
                            "I recommend MeadowDB.")
    followup, answer = split_followup(path)
    with follower(db) as child, path.open("ab", buffering=0) as stream:
        wait_for_scan(child, db, path, 1)
        before = mcp(db, "recall", project=PROJECT)
        original, = before["evidence"]
        require(original["text"] == STEERED[0] and before["answers"][0]["status"] == "confirmed",
                "Initial choice was missing.")
        source = ("--project", PROJECT, "--source-id", original["source_id"])
        require(gm(db, "forget", *source)["changed"], "Could not park the initial choice.")
        stream.write(followup)
        wait_for_scan(child, db, path, 1)
        require(gm(db, "restore", *source)["changed"], "Could not restore the original.")
        restored = mcp(db, "recall", project=PROJECT)
        stream.write(answer)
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
        exercise(interrupted)
        exercise(filtered_followup)
        exercise(forked)
        exercise(reverted)
        exercise(origins)
        exercise(reconciled_fork)
    except (Exception, KeyboardInterrupt) as error:
        raise SystemExit(f"Codex rehearsal failed ({type(error).__name__}).") from None
    print("Fresh MCP readers found WillowDB, then AspenDB after an offline change.")
    print("Four originals retained their native IDs and timestamps. Cedar stayed a suggestion.")
    print("A same-turn change kept both user messages and the reply together through forgetting.")
    print("Interrupting an answer preserved the original decision and its citation.")
    print("A filtered follow-up left the restored original intact without a decision or reply.")
    print("Two forks kept six originals. Forgetting BayDB revived neither ElmDB nor MapleDB.")
    print("A revert preserved ThornDB as history and recovered RoseDB after an index outage.")
    print("One profile kept two Atlas projects, Lantern and a personal conversation distinct across a restart.")
    print("One explicit decision settled two conflicting accounts across inherited conversations.")
    print("Temporary Codex profiles and databases were removed.")
