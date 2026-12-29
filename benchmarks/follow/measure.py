#!/usr/bin/env python3
"""Exercise 20 projectless conversations in isolated PostgreSQL rehearsals."""

import argparse
import hashlib
import json
import math
import os
import platform
import re
import runpy
import statistics
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path
from threading import Barrier

LAB = runpy.run_path(str(Path(__file__).resolve().parents[2] / "scripts/lab"))
GM, require = LAB["GM"], LAB["require"]
AT, SENT = "2027-01-07T12:00:00Z", "2027-01-06T10:00:00Z"
CWD, TURN, MESSAGE = "/demo/Personal", "turn-1", "msg-1"
N, PAUSE = 20, 0.075
now = time.perf_counter_ns


def line(**obj):
    return (json.dumps(obj) + "\n").encode()


def elapsed(start, end):
    return round((end - start) / 1e6, 3)


def summary(data):
    return {"n": len(data), "p50": round(statistics.median(data), 3),
            "p95": sorted(data)[math.ceil(0.95 * len(data)) - 1], "max": max(data)}


def confirm_no_dialogue(query):
    tables = query("SELECT quote_ident(relname) FROM pg_class WHERE "
                   "relnamespace='gm'::regnamespace AND relkind IN ('r','p','m')").splitlines()
    require(tables and query("SELECT count(*) FROM gm.sources") == "0", "Premature source.")
    require(int(query("SELECT count(*) FROM gm.intake_slots WHERE state='missing' "
                      "AND part='prompt' AND source_id IS NULL")) == N, "Missing signal.")
    checks = [f"SELECT FROM ONLY gm.{table} t WHERE lower(to_jsonb(t)::text) LIKE '%windlake%'"
              for table in tables]
    require(query("SELECT EXISTS (" + " UNION ALL ".join(checks) + ")") == "f",
            "Signal text present in committed rows.")
    return len(tables)


def check(view, session, text, choice):
    """Only a pending response may be retried. Any incorrect answer fails."""
    scope = f"sim-{session}"
    require(view["project"] == scope and view["failed"] == 0, "Failed or misrouted recall.")
    choices = set(re.findall(r"Windlake\d+DB", json.dumps(view)))
    if view["awaiting_transcript"] or view["pending"]:
        require(not (view["answers"] or view["summary"] or view["evidence"])
                and view["pending"] <= 1 and not choices, "Premature answer or duplicate.")
        return False
    require(not view["excluded"] and choices == {choice}, "Exclusion or incorrect scope.")
    evidence, = view["evidence"]
    origin = evidence["origin"]
    require(evidence["text"] == text and evidence["project"] == scope
            and evidence["revision"] == 1 and evidence["speaker"] == "Riley"
            and evidence["said_on"] == SENT[:10] and evidence["learned_on"] == AT[:10],
            "Source mismatch.")
    require(origin["app"] == "Codex" and origin["workspace_id"] == "fiction-studio"
            and origin["conversation_id"] == session and origin["turn_id"] == TURN
            and origin["message_id"] == MESSAGE and origin["sent_at"] == SENT
            and origin["project"] is None and origin["project_id"] is None,
            "Incorrect native origin.")
    answer, = view["answers"]
    citation, = answer["citations"]
    brief, = view["summary"]
    source = {"source_id": evidence["source_id"], "revision": 1}
    require(answer["key"] == "database" and answer["status"] == "confirmed"
            and answer["value"] == choice and citation["value"] == choice
            and citation["speaker"] == "Riley" and citation.items() >= source.items()
            and brief["sources"] == [source] and choice in brief["text"],
            "Decision, summary or citation mismatch.")
    return True


def stop(process):
    process.terminate()
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        process.kill()
        process.wait()


def trial(database, number):
    env = LAB["environment"](database)
    require(database.startswith("gm27_test_") and env["GM_DATABASE"] == database,
            "Expected a disposable lab database.")
    home = LAB["RUN"].parent / "rehearsals"
    LAB["private_directory"](home, create=True)
    folder = home / database

    def query(sql):
        return LAB["query"](sql, database).decode().strip()

    def call(*args, payload=b""):
        start = now()
        result = subprocess.run([GM, *args], env=env, cwd=folder, input=payload,
                                stdout=subprocess.PIPE, timeout=15, check=True)
        end = now()
        return json.loads(result.stdout), start, end

    with ExitStack() as stack:
        folder.mkdir(mode=0o700)
        stack.callback(folder.rmdir)
        call("init")
        entries = []
        for i in range(1, N + 1):
            session = f"fiction-burst-{i:02d}"
            choice = f"Windlake{number:02d}{i:02d}DB"
            text = f"I chose {choice} as the database."
            file = (folder / f"{session}.jsonl").open("xb")
            stack.callback(Path(file.name).unlink)
            stack.callback(file.close)
            file.write(line(type="session_meta", payload=dict(
                id=session, originator="Codex Desktop", thread_source="user", cwd=CWD)))
            file.flush()
            entries.append((session, text, choice, file))

        follower = subprocess.Popen([GM, "follow-fixtures", "--at", AT], env=env, cwd=folder,
                                    stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)
        stack.callback(stop, follower)
        deadline = time.monotonic() + 15
        while int(query("SELECT count(*) FROM gm.intake_sessions WHERE cursor_bytes>0 "
                        "AND projectless AND hook_mode='signal'")) != N:
            require(follower.poll() is None and time.monotonic() < deadline, "Headers not ready.")
            time.sleep(PAUSE)

        signals, writes = Barrier(N, timeout=15), Barrier(N, timeout=15)

        def signal(entry):
            session, text, _, _ = entry
            payload = line(hook_event_name="UserPromptSubmit", session_id=session,
                           turn_id=TURN, cwd=CWD, prompt=text)
            signals.wait()
            receipt, start, end = call("intake", "signal", "--project", f"sim-{session}",
                                       "--session", session, "--no-project", "--at", AT,
                                       "--hook-output", payload=payload)
            require(receipt == {}, "Expected a quiet signal receipt.")
            return start, end

        def recall(entry):
            session, text, choice, _ = entry
            view, _, end = call("recall", "--project", f"sim-{session}")
            require(follower.poll() is None, "Follower exited early.")
            return check(view, session, text, choice), end

        def append(entry):
            _, text, _, file = entry
            row = line(type="response_item", timestamp=SENT, payload=dict(
                type="message", id=MESSAGE, role="user",
                content=[dict(type="input_text", text=text)],
                internal_chat_message_metadata_passthrough=dict(
                    turn_id=TURN, content_item_kinds=["text"])))
            writes.wait()
            file.write(row)
            file.close()
            closed = now()
            reads = 0
            while True:
                ready, end = recall(entry)
                reads += 1
                require(end - closed < 15e9, "Readback timeout.")
                if ready:
                    return closed, elapsed(closed, end), reads
                time.sleep(PAUSE)

        with ThreadPoolExecutor(max_workers=N) as pool:
            times = list(pool.map(signal, entries))
            overlap = elapsed(max(t[0] for t in times), min(t[1] for t in times))
            require(overlap > 0, "Signal invocations did not all overlap.")
            tables = confirm_no_dialogue(query)
            require(all(not ready for ready, _ in pool.map(recall, entries)), "Early answer.")
            samples = list(pool.map(append, entries))
        require(query("SELECT count(*) FROM gm.sources") == str(N)
                and int(query("SELECT count(DISTINCT project) FROM gm.sources WHERE "
                              "revision=1 AND state='ready'")) == N, "Unexpected row count.")
        closed, latencies, count = zip(*samples)
        return {"round": number, "tables_checked": tables, "verified": N,
                "signal_overlap_ms": overlap, "close_span_ms": elapsed(min(closed), max(closed)),
                "signal_ms": [elapsed(start, end) for start, end in times],
                "close_to_read_ms": latencies, "reads": count}


def binary_hash():
    with GM.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--smoke", action="store_true", help="Run one round")
    args = parser.parse_args()
    LAB["verify_server"]()
    before = binary_hash()
    print(platform.system(), platform.machine(), "Python", platform.python_version(),
          "PostgreSQL", LAB["query"]("SHOW server_version").decode().strip(),
          "gm SHA-256", before, file=sys.stderr)
    rounds = []
    for i in range(1, 2 if args.smoke else 6):
        with LAB["scratch_database"]() as db:
            result = trial(db, i)
        require(binary_hash() == before, "Rebuild detected during measurement.")
        print("Verified round", i, file=sys.stderr)
        rounds.append(result)
    totals = {k: summary([v for row in rounds for v in row[k]])
              for k in ("signal_ms", "close_to_read_ms")}
    print(json.dumps({"conversations": N, "poll_sleep_ms": PAUSE * 1000,
                      "summary": totals, "rounds": rounds}, indent=2))


if __name__ == "__main__":
    main()
