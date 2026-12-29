"""Measure local, unbound MCP recall against disposable fictional PostgreSQL data."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import runpy
import select
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
LAB = runpy.run_path(str(ROOT / "scripts/lab"))
require = LAB["require"]
LIMIT = 128 * 1024
REPEATS = 7
DATE = "2027-01-03"
NOTE = "Progress review included usability, observability and reliability. " * 110


def project(i):
    return f"lantern-{i:08x}"


def choices(i):
    return {
        "database": ("L3", f"River{i:03d}DB"),
        "language": ("L4", f"Sage{i:03d}"),
        "engine": ("L5", f"Cedar{i:03d}"),
    }


def record(**kwargs):
    return (json.dumps(kwargs, separators=(",", ":")) + "\n").encode()


def check_snapshot(snapshot, i, notes=0):
    expected = choices(i)
    require(snapshot["project"] == project(i) and not snapshot["pending"]
            and not snapshot["failed"] and not snapshot["awaiting_transcript"]
            and not snapshot["excluded"], "Wrong project or incomplete processing.")
    require(len(snapshot["answers"]) == len(expected)
            and {a["key"] for a in snapshot["answers"]} == expected.keys(),
            "Unexpected choice count or key.")
    evidence = {e["source_id"]: e for e in snapshot["evidence"]}
    require(len(evidence) == len(snapshot["evidence"]) == len(expected) + notes,
            "Missing or duplicate evidence.")
    for answer in snapshot["answers"]:
        source, value = expected[answer["key"]]
        citation, = answer["citations"]
        original = evidence[source]
        where = original["origin"]
        require(answer["value"] == value and answer["status"] == "confirmed"
                and answer["reason"] is None and citation["source_id"] == source
                and citation["value"] == value and citation["speaker"] == "Riley"
                and citation["said_on"] == citation["learned_on"] == DATE
                and citation["revision"] == original["revision"] == 1
                and where["project_id"] == where["conversation_id"] == project(i)
                and where["message_id"] == source and value in original["text"],
                "Choice or original source mismatch.")
    for n in range(notes):
        require(evidence[f"N{n}"]["text"] == NOTE, "A note was clipped.")


def capture(gm, i, source, text):
    receipt = gm("capture", payload=record(request_id=f"publish-{source}", message={
        "project": project(i), "speaker": "Riley", "role": "lead",
        "source_id": source, "revision": 1, "said_on": DATE, "learned_on": DATE,
        "text": text,
    }))
    require(receipt["status"] == "accepted", "A fictional message was not captured.")


def populate(gm, previous, count, old_notes, notes):
    for i in range(previous + 1, count + 1):
        for key, (source, value) in choices(i).items():
            label = "memory engine" if key == "engine" else key
            capture(gm, i, source,
                    f"Today, January 3, I chose {value} as the {label} for Project Lantern.")
    for n in range(old_notes, notes):
        capture(gm, count, f"N{n}", NOTE)
    require(gm("worker", "--drain")["processed"] == 3 * (count - previous) + notes - old_notes,
            "Unexpected worker count.")


def fresh(binary, env, arguments):
    # Each sample is a new session. Measure the handshake and all requested reads
    # from process creation to the last complete response, excluding fixture writes.
    hello = record(jsonrpc="2.0", id=1, method="initialize", params={
        "protocolVersion": "2025-11-25", "capabilities": {},
        "clientInfo": {"name": "personal-scale", "version": "1"}})
    frames = [record(jsonrpc="2.0", id=i, method="tools/call", params={
        "name": "recall", "arguments": args}) for i, args in enumerate(arguments, 2)]
    start = time.perf_counter_ns()
    with subprocess.Popen([binary, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          env=env) as child:
        def exchange(frame):
            child.stdin.write(frame)
            child.stdin.flush()
            if not select.select([child.stdout], [], [], 10)[0]:
                child.kill()
                raise RuntimeError("Timed out waiting for an MCP response.")
            return child.stdout.readline()

        handshake = exchange(hello)
        child.stdin.write(record(jsonrpc="2.0", method="notifications/initialized"))
        rows = [exchange(frame) for frame in frames]
        child.stdin.close()
        elapsed = round((time.perf_counter_ns() - start) / 1_000_000, 3)
        require(child.stdout.read() == b"", "Unexpected extra MCP output.")
        _, status, usage = os.wait4(child.pid, 0)
        child.returncode = os.waitstatus_to_exitcode(status)
        require(child.returncode == 0 and json.loads(handshake)["id"] == 1,
                "MCP startup failed.")
    rss = usage.ru_maxrss if sys.platform == "darwin" else usage.ru_maxrss * 1024
    results = []
    size = 0
    for i, row in enumerate(rows, 2):
        reply = json.loads(row)
        require(reply["id"] == i, "Unexpected MCP response order.")
        result = reply["result"]
        item, = result["content"]
        n = len(item["text"].encode())
        require(n <= LIMIT, "MCP exceeded the response budget.")
        size += n
        if result["isError"]:
            require("exceeds 128 KiB" in item["text"], "Unexpected MCP tool error.")
            results.append(None)
        else:
            results.append(json.loads(item["text"]))
    return results, {"cold_ms": elapsed, "peak_rss_bytes": rss, "tool_bytes": size}


def repeat(binary, env, args, verify):
    samples = []
    for _ in range(REPEATS):
        rows, point = fresh(binary, env, args)
        verify(rows)
        samples.append(point)
    return {"median": {k: statistics.median(s[k] for s in samples) for k in samples[0]},
            "samples": samples}


def check_subset(result, reference):
    """Matching or paged originals must never change the decision or its basis."""
    require(result and result.get("evidence_complete") is False,
            "Partial evidence missing a coverage marker.")
    for key in reference.keys() - {"evidence"}:
        require(result[key] == reference[key], "Projection changed the resolved view.")
    records = {r["source_id"]: r for r in reference["evidence"]}
    require(result["evidence"] and all(records.get(r["source_id"]) == r
                                       for r in result["evidence"]),
            "Partial evidence differs from the unfiltered original.")


def walk(binary, env, reference):
    """Reopen each continuation with an independent client, on unchanged input."""
    args = {"project": reference["project"]}
    expected = {r["source_id"]: r for r in reference["evidence"]}
    seen = set()
    pages = 0
    while True:
        rows, _ = fresh(binary, env, [args])
        page, = rows
        check_subset(page, reference)
        for r in page["evidence"]:
            require(r["source_id"] not in seen, "A source repeated across pages.")
            seen.add(r["source_id"])
        pages += 1
        cursor = page.get("next_after_source")
        if not cursor:
            break
        require(cursor != args.get("after_source"), "The cursor did not advance.")
        args["after_source"] = cursor
    require(seen == expected.keys(), "Incomplete traversal of visible originals.")
    return {"pages": pages, "originals": len(seen)}


def check_access(binary, env, gm, count):
    """Reread a corrected then withdrawn decision on separate fresh sessions."""
    key = project(count)
    prior = choices(count)["database"][1]
    replacement = "CoralDB"
    receipt = gm("capture", payload=record(request_id="correct-L3", message={
        "project": key, "speaker": "Riley", "role": "lead",
        "source_id": "L3", "revision": 2, "said_on": DATE, "learned_on": "2027-01-04",
        "text": f"Today, January 3, I chose {replacement} as the database for Project Lantern.",
    }))
    require(receipt["status"] == "accepted" and gm("worker", "--drain")["processed"] == 1,
            "Correction was not processed.")
    queries = [{"query": prior}, {"query": prior, "known_by": DATE}, {"query": replacement}]
    views, _ = fresh(binary, env, queries)
    require(views[0]["projects"] == [], "The prior value still matched current recall.")
    for view, revision, value in zip(views[1:], [1, 2], [prior, replacement]):
        match, = view["projects"]
        original, = match["evidence"]
        answer, = (a for a in match["answers"] if a["key"] == "database")
        require(match["project"] == key and original["source_id"] == "L3"
                and original["revision"] == revision and answer["value"] == value
                and answer["citations"][0]["revision"] == revision,
                "Wrong decision or source revision.")
    require(gm("revoke", "--project", key, "--source-id", "L3")["revoked"],
            "Withdrawal did not complete.")
    views, _ = fresh(binary, env, queries)
    require(all(v["projects"] == [] for v in views)
            and all(name not in json.dumps(views) for name in (prior, replacement)),
            "A hidden source affected a current or historical search.")
    result = {"searches": 6, "revision_checks": 2, "withdrawn_matches": 0}
    if count > 1:
        source, value = choices(count - 1)["database"]
        other, _ = fresh(binary, env, [{"query": value}])
        sibling, = other[0]["projects"]
        evidence, = sibling["evidence"]
        require(sibling["project"] == project(count - 1) and evidence["source_id"] == source
                and value in evidence["text"], "Withdrawal obscured an unrelated project.")
        result.update(searches=7, same_id_elsewhere_visible=True)
    return result


def trial(binary, env, gm, count, notes, baseline):
    full = gm("recall")
    scopes = full["projects"]
    require(len(scopes) == count, "Missing project in CLI reference.")
    for i, snapshot in enumerate(scopes, 1):
        check_snapshot(snapshot, i, notes)
    full_size = len(record(**full)) - 1
    expected_ids = [project(i) for i in range(1, count + 1)]
    overflow = full_size > LIMIT

    def check_global(rows):
        value, = rows
        require(value and value["scope"] == "all", "Unexpected unbound scope.")
        if overflow:
            require(value["too_large"] and value["project_ids"] == expected_ids
                    and "projects" not in value and "next_after_project" not in value,
                    "Expected a complete directory without partial answers.")
        else:
            require(value == full, "The bounded MCP result differs from the CLI.")

    report = {"projects": count, "choices": count * 3, "notes": notes,
              "reference_bytes": full_size, "mode": "directory" if overflow else "inline",
              "all_work": repeat(binary, env, [{}], check_global)}
    scoped = [{"project": project(count)}]
    large = len(record(**scopes[-1])) - 1 > LIMIT

    def check_named(rows):
        value, = rows
        if large and baseline:
            require(value is None, "Expected an explicit oversized-project failure.")
        elif large:
            check_subset(value, scopes[-1])
            require(value.get("next_after_source"), "Missing evidence continuation.")
        else:
            require(value == scopes[-1], "Selected project differs from reference.")

    report["named_project"] = repeat(binary, env, scoped, check_named)
    mode = "explicit_error" if baseline else "paged"
    report["named_project"]["mode"] = mode if large else "inline"
    if not baseline:
        if large:
            report["traversal"] = walk(binary, env, scopes[-1])
        source, value = choices(count)["database"]

        def one_original(match):
            check_subset(match, scopes[-1])
            evidence, = match["evidence"]
            require(evidence["source_id"] == source and value in evidence["text"],
                    "A targeted read returned the wrong original.")

        def check_query(rows):
            result, = rows
            require(result["scope"] == "all", "Literal lookup changed search scope.")
            matching, = result["projects"]
            one_original(matching)

        report["literal"] = repeat(binary, env, [{"query": value.swapcase()}], check_query)
        rows, _ = fresh(binary, env, [{"project": project(count), "source_id": source}])
        one_original(rows[0])
        report["direct_source_verified"] = True
    if count == 100 and overflow and not large:
        # Worst case for a reader searching by database name alone. The unique
        # value sits in the last group and the directory contains only IDs.
        queries = [{}] + [{"project": p} for p in expected_ids]
        rows, stats = fresh(binary, env, queries)
        check_global(rows[:1])
        require(rows[1:] == scopes, "Directory reader lost or mixed a project.")
        target = choices(count)["database"][1]
        matches = [r["project"] for r in rows[1:]
                   if any(a["value"] == target for a in r["answers"])]
        require(matches == expected_ids[-1:], "Wrong database search match.")
        report["full_scan"] = {"calls": len(queries), "matched_projects": len(matches), **stats}
    return report


def benchmark(executable, baseline=False):
    os.umask(0o077)
    LAB["verify_server"]()
    report = {"platform": f"{platform.system()} {platform.machine()}",
              "postgres": LAB["query"]("SHOW server_version").decode().strip(),
              "python": platform.python_version(), "repeats": REPEATS,
              "tool_limit_bytes": LIMIT, "note_bytes": len(NOTE.encode()), "trials": []}
    with tempfile.TemporaryDirectory(dir=LAB["LOCAL"]) as folder:
        binary = Path(shutil.copy2(executable, Path(folder) / "gm"))
        report["binary_sha256"] = hashlib.sha256(binary.read_bytes()).hexdigest()
        for cases in [((1, 0), (1, 16), (1, 17), (1, 20)),
                      ((20, 0), (43, 0), (44, 0), (100, 0))]:
            with LAB["scratch_database"]() as database:
                require(database.startswith("gm27_test_"), "Expected a disposable database.")
                env = LAB["environment"](database)

                def gm(*args, payload=b""):
                    return json.loads(subprocess.check_output(
                        [binary, *args], env=env, input=payload, timeout=30))

                gm("init")
                previous = old_notes = 0
                for count, notes in cases:
                    populate(gm, previous, count, old_notes, notes)
                    result = trial(binary, env, gm, count, notes, baseline)
                    print(count, notes, result["reference_bytes"], result["mode"],
                          result["named_project"]["mode"], file=sys.stderr, flush=True)
                    report["trials"].append(result)
                    previous, old_notes = count, notes
                if not baseline:
                    result["access"] = check_access(binary, env, gm, previous)
    return report


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", action="store_true",
                        help="Expect the original directory and oversize errors without search.")
    print(json.dumps(benchmark(LAB["GM"], parser.parse_args().baseline), indent=2))
