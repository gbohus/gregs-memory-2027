#!/usr/bin/env python3
"""Historical comparison of PostgreSQL notifications and the worker timeout.

    Use commit 2265d47 for the original direct hook behavior.

Builds use a temporary snapshot and each round uses a new lab scratch database.
Only numeric results go to stdout. Progress and version information go to stderr.
"""

import argparse
import filecmp
import hashlib
import json
import math
import platform
import runpy
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LAB = runpy.run_path(str(ROOT / "scripts/lab"))
require = LAB["require"]
FIRST, SECOND = "direct-delay", "sim-delay"
SESSION = "fiction-delay"
AT = "2027-01-03T10:00:00Z"
TEXT = "I chose FernDB as the database."
WARMUP = 2
POLL = 0.075
NOTIFY = b'tx.batch_execute("NOTIFY gm_pending").await?;'
ARCHIVED_INPUT = "790bf20a413ca09ec8c085b650894324a434295d6cf1f09440b589415457a790"


def archived_inputs():
    """Refuse a different capture contract before touching the lab."""
    inputs = ["Cargo.toml", "Cargo.lock", "tests/fixtures/codex-lab/baseline.jsonl",
              "web/app.js", "web/index.html", "web/style.css"]
    files = [ROOT / name for name in inputs]
    files.extend(ROOT.glob("src/**/*.rs"))
    files.extend(ROOT.glob("sql/*.sql"))
    digest = hashlib.sha256()
    snapshot = {}
    for path in sorted(files):
        relative = path.relative_to(ROOT)
        data = path.read_bytes()
        digest.update(str(relative).encode() + b"\0" + hashlib.sha256(data).digest())
        snapshot[relative] = data
    if digest.hexdigest() != ARCHIVED_INPUT:
        raise SystemExit("Archived benchmark. Direct hook text was measured at commit 2265d47. "
                         "Current hooks signal metadata only. See benchmarks/capture/README.md "
                         "or run benchmarks/follow/measure.py for the transcript path.")
    print("Input SHA-256", digest.hexdigest(), file=sys.stderr)
    return snapshot


def builds(directory, snapshot):
    """Build twice from one input snapshot, with only the notification removed."""
    project = directory / "build"
    env = LAB["environment"]()
    cache = Path(env["CARGO_HOME"]) / "registry"
    for kind in ("index", "cache"):
        for folder in (cache / kind).glob("index.crates.io-*"):
            shutil.copytree(folder, directory / "cargo/registry" / kind / folder.name)
    env.update(CARGO_HOME=str(directory / "cargo"), CARGO_TARGET_DIR=str(directory / "target"))
    for relative, data in snapshot.items():
        target = project / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
    store = project / "src/store.rs"
    original = store.read_bytes()
    require(original.count(NOTIFY) == 1, "Expected exactly one notification statement.")
    binaries = {}
    for arm, data in (("notify", original), ("poll", original.replace(NOTIFY, b""))):
        store.write_bytes(data)
        subprocess.run(["cargo", "build", "--quiet", "--locked", "--offline", "--bin", "gm"],
                       cwd=project, env=env, check=True)
        (directory / arm).mkdir()
        binaries[arm] = directory / arm / "gm"
        shutil.copy2(directory / "target/debug/gm", binaries[arm])
    require(not filecmp.cmp(binaries["poll"], binaries["notify"], shallow=False), "Builds identical.")
    return binaries


def summary(samples):
    return {"n": len(samples), "p50": round(statistics.median(samples), 3),
            "p95": sorted(samples)[math.ceil(0.95 * len(samples)) - 1], "max": max(samples)}


def measure(database, gm, pairs, live):
    env = LAB["environment"](database)
    require(database.startswith("gm27_test_") and env["GM_DATABASE"] == database,
            "A disposable lab database is required.")

    def call(*args, payload=None):
        raw = b"" if payload is None else json.dumps(payload).encode()
        started = time.perf_counter_ns()
        reply = subprocess.run([gm, *args], input=raw, stdout=subprocess.PIPE,
                               cwd=gm.parent, env=env, timeout=15, check=True)
        finished = time.perf_counter_ns()
        return json.loads(reply.stdout), round((finished - started) / 1e6, 3), finished

    def write(project, n):
        turn = f"turn-{n}"
        if project == SECOND:
            receipt, ms, end = call(
                "intake", "hook", "--project", SECOND, "--session", SESSION, "--at", AT,
                payload=dict(session_id=SESSION, turn_id=turn, cwd="/demo/Atlas",
                             transcript_path=None, model="test", permission_mode="default",
                             hook_event_name="UserPromptSubmit", prompt=TEXT))
            require(receipt["paused"] is False and receipt["stored"] == n,
                    "Unexpected intake pause or missing receipt.")
        else:
            message = dict(project=FIRST, source_id=turn, revision=1, speaker="Riley",
                           role="lead", text=TEXT, said_on=AT[:10], learned_on=AT[:10])
            origin = dict(app="Codex", workspace_id="fiction-studio", workspace="Fictional studio",
                          project_id="atlas", project="Atlas", conversation_id="fiction-control",
                          conversation="Database review", message_id=turn)
            receipt, ms, end = call("capture", payload=dict(request_id=turn, message=message,
                                                           origin=origin))
            require(receipt["status"] == "accepted", "Unexpected direct receipt.")
        return ms, end

    def snapshot(project, count):
        view, _, finished = call("recall", "--project", project)
        require(view["project"] == project and view["failed"] == 0, "Invalid reader scope or error.")
        require(not view["awaiting_transcript"] and not view["excluded"], "Incomplete history.")
        evidence = view["evidence"]
        require(view["pending"] + len(evidence) == count, "Missing or duplicate capture.")
        if view["pending"]:
            require(not view["answers"] and not view["summary"], "Unqualified pending answer.")
        else:
            keys = {(x["source_id"], x["revision"]) for x in evidence}
            turn_key = "turn_id" if project == SECOND else "message_id"
            turns = {x["origin"][turn_key] for x in evidence}
            require(turns == {f"turn-{n}" for n in range(1, count + 1)}, "Wrong turn set.")
            require(len(keys) == count and all(x["text"] == TEXT and x["revision"] == 1
                                               and x["speaker"] == "Riley" for x in evidence),
                    "Source identity or content mismatch.")
            answer = next((a for a in view["answers"] if a["key"] == "database"), None)
            require(answer and answer["status"] == "confirmed" and answer["value"] == "FernDB",
                    "Incorrect or missing decision.")
            citations = answer["citations"]
            require(len(citations) == count and {(c["source_id"], c["revision"]) for c in citations} == keys,
                    "Decision citations do not match the recorded turns.")
        return view["pending"], finished

    call("init")
    samples = {FIRST: [], SECOND: []}
    count = WARMUP + pairs
    for i in range(1, count + 1):
        for project in ((FIRST, SECOND) if i % 2 else (SECOND, FIRST)):
            ms, _ = write(project, i)
            if i > WARMUP:
                samples[project].append(ms)
    for project in samples:
        require(snapshot(project, count)[0] == count, "Worker was active during receipt test.")
    drained, drain_ms, _ = call("worker", "--drain")
    require(drained["processed"] == 2 * count, "Incorrect drain count.")
    for project in samples:
        require(snapshot(project, count)[0] == 0, "Incomplete drain.")

    # Give the worker one untimed turn before measuring serial prompts.
    live_receipts, visibility, reads = [], [], []
    write(SECOND, count + 1)
    worker = subprocess.Popen([gm, "worker"], env=env, cwd=gm.parent, stdin=subprocess.DEVNULL,
                              stdout=subprocess.DEVNULL)
    try:
        for i in range(live + 1):
            if i:
                ms, receipt_time = write(SECOND, count + i + 1)
                live_receipts.append(ms)
            deadline = time.monotonic() + 15
            attempts = 0
            while True:
                require(worker.poll() is None, "Worker exited early.")
                pending, seen_time = snapshot(SECOND, count + i + 1)
                attempts += 1
                if pending == 0:
                    break
                require(time.monotonic() < deadline, "Timed out waiting for the latest turn.")
                time.sleep(POLL)
            if i:
                visibility.append(round((seen_time - receipt_time) / 1e6, 3))
                reads.append(attempts)
    finally:
        worker.terminate()
        try:
            worker.wait(timeout=5)
        except subprocess.TimeoutExpired:
            worker.kill()
            worker.wait()

    return {
        "pending_each": count, "drained": drained["processed"], "drain_ms": drain_ms,
        "validated_turns": 2 * count + live + 1, "reads": reads,
        "ms": {"direct_receipt": samples[FIRST], "hook_receipt": samples[SECOND],
               "live_hook_receipt": live_receipts, "receipt_to_visible": visibility},
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--smoke", action="store_true", help="Run one small round per build")
    args = parser.parse_args()
    snapshot = archived_inputs()
    LAB["verify_server"]()
    print(platform.system(), platform.machine(), "Python", platform.python_version(),
          "PostgreSQL", LAB["query"]("SHOW server_version").decode().strip(),
          subprocess.check_output(["rustc", "-V"], text=True).strip(), file=sys.stderr)
    order = ["poll", "notify"] if args.smoke else ["poll", "notify", "notify", "poll"]
    pairs, live = (1, 1) if args.smoke else (20, 12)
    results = {"warmup_pairs": WARMUP, "live_warmups": 1, "reader_sleep_ms": POLL * 1000,
               "poll": [], "notify": [], "summary_ms": {}}
    with tempfile.TemporaryDirectory(prefix="gm27-wakeup-") as temp:
        binaries = builds(Path(temp), snapshot)
        for index, arm in enumerate(order, 1):
            print(f"Round {index} of {len(order)} ({arm})", file=sys.stderr, flush=True)
            with LAB["scratch_database"]() as database:
                sample = measure(database, binaries[arm], pairs, live)
            results[arm].append({"round": index, **sample})
    for arm in ("poll", "notify"):
        rows = results[arm]
        results["summary_ms"][arm] = {
            key: summary([v for row in rows for v in row["ms"][key]])
            for key in rows[0]["ms"]
        }
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
