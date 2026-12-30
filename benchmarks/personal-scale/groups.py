"""Compare two prebuilt local readers on the same disposable PostgreSQL groups.
Run python3 -B benchmarks/personal-scale/groups.py BASELINE CANDIDATE > report.json.
Only the baseline seeds each size. Both must support the resulting schema and extractor.
Every sample launches a new MCP process. PostgreSQL and filesystem caches stay warm.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import select
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

from measure import LAB, LIMIT, capture, choices, project, record, require

SIZES = (1000, 4000, 6000)


def seed(binary, db, env, count):
    require(db.startswith("gm27_test_") and db == env["GM_DATABASE"], "Not a scratch DB.")
    require(count in SIZES, "Unexpected fixture size.")

    def gm(*args, payload=b""):
        return json.loads(subprocess.check_output([binary, *args], env=env, input=payload, timeout=20))

    gm("init")
    # Both the template and the last group (the actual target) take the normal write path.
    for i in (1, count):
        source, value = choices(i)["database"]
        capture(gm, i, source, f"Today, January 3, I chose {value} as the database for Project Lantern.")
    require(gm("worker", "--drain")["processed"] == 2, "Template processing failed.")

    # Clone all remaining groups from the first ready decision. Project, conversation and
    # display identity move together to preserve Origin::local. Only the database value in
    # the body and claim changes. Reuse the project-local L3, request ID, speaker, role,
    # dates, extractor, state and receipt/processing times. No references or dependencies.
    # The application trigger builds claim_history from each clone.
    LAB["query"](f"""
        BEGIN;
        CREATE TEMP TABLE fixture ON COMMIT DROP AS
        SELECT 'lantern-' || lpad(to_hex(i),8,'0') AS id,
               'River' || lpad(i::text,greatest(3,length(i::text)),'0') || 'DB' AS label
        FROM generate_series(2,{count-1}) AS i;
        INSERT INTO gm.origins(project,source_id,speaker,role)
        SELECT f.id,o.source_id,o.speaker,o.role
        FROM gm.origins o CROSS JOIN fixture f WHERE o.project='{project(1)}';
        INSERT INTO gm.locations(project,source_id,location)
        SELECT f.id,l.source_id,l.location || jsonb_build_object(
              'project_id',f.id,'project',f.id,'conversation_id',f.id)
        FROM gm.locations l CROSS JOIN fixture f
        WHERE l.project='{project(1)}' AND l.revision IS NULL;
        INSERT INTO gm.sources(project,source_id,revision,said_on,learned_on,body,recorded_at,
                               state,claims,processed_at,extractor_version)
        SELECT f.id,s.source_id,s.revision,s.said_on,s.learned_on,
               replace(s.body,'River001DB',f.label),s.recorded_at,s.state,
               jsonb_set(s.claims,'{{0,value}}',to_jsonb(f.label)),s.processed_at,s.extractor_version
        FROM gm.sources s CROSS JOIN fixture f WHERE s.project='{project(1)}';
        INSERT INTO gm.requests(project,request_id,source_id,revision,received_at)
        SELECT f.id,r.request_id,r.source_id,r.revision,r.received_at
        FROM gm.requests r CROSS JOIN fixture f WHERE r.project='{project(1)}';
        COMMIT;
        ANALYZE gm.origins; ANALYZE gm.sources; ANALYZE gm.locations; ANALYZE gm.claim_history;
    """, db)
    counts = LAB["query"](f"""
        SELECT json_build_array(count(*),count(DISTINCT s.project),
                 count(DISTINCT s.claims#>>'{{0,value}}'),
                 count(*) FILTER (WHERE strpos(body,'{value}')>0))
        FROM gm.sources s JOIN gm.origins o USING(project,source_id)
        JOIN gm.locations l ON (l.project,l.source_id)=(s.project,s.source_id) AND l.revision IS NULL
        JOIN gm.claim_history h ON (h.project,h.source_id,h.revision,h.extractor_version)=
                                   (s.project,s.source_id,s.revision,s.extractor_version)
        WHERE o.revoked_at IS NULL AND o.forgotten_at IS NULL AND o.role='lead' AND o.speaker='Riley'
          AND s.state='ready' AND s.claims=h.claims AND s.claims#>>'{{0,key}}'='database'
          AND strpos(body,s.claims#>>'{{0,value}}')>0 AND l.location->>'conversation_id'=s.project
          AND l.location->>'project_id'=s.project AND l.location->>'message_id'=s.source_id
    """, db)
    require(json.loads(counts) == [count, count, count, 1], "Invalid fixture or target.")
    oracle = gm("recall", "--project", project(count))
    answer, = oracle["answers"]
    citation, = answer["citations"]
    evidence, = oracle["evidence"]
    require(oracle["project"] == project(count) == evidence["origin"]["conversation_id"]
            and evidence["source_id"] == source and value in evidence["text"]
            and answer["key"] == "database" and answer["value"] == value == citation["value"]
            and answer["status"] == "confirmed"
            and citation["source_id"] == source and citation["revision"] == 1
            and citation["speaker"] == "Riley", "Wrong target.")
    return value, oracle


def sample(binary, env, args, case, oracle):
    # Match measure.fresh's timing boundary, but record generic tool errors such as a
    # server-side deadline instead of aborting on the first one. No result decoding in timer.
    hello = record(jsonrpc="2.0", id=1, method="initialize", params={
        "protocolVersion": "2025-11-25", "capabilities": {},
        "clientInfo": {"name": "personal-scale", "version": "1"}})
    call = record(jsonrpc="2.0", method="notifications/initialized") + record(
        jsonrpc="2.0", id=2, method="tools/call", params={"name": "recall", "arguments": args})
    start = time.perf_counter_ns()
    with subprocess.Popen([binary, "mcp"], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as p:
        def exchange(frame):
            p.stdin.write(frame)
            p.stdin.flush()
            if not select.select([p.stdout], [], [], 12)[0]:
                p.kill()
                raise RuntimeError("No response after 12s.")
            return p.stdout.readline()
        handshake = exchange(hello)
        ready = time.perf_counter_ns()
        line = exchange(call)
        end = time.perf_counter_ns()
        p.stdin.close()
        require(p.wait(timeout=10) == 0 and not p.stdout.read(), "Unexpected MCP shutdown.")
    reply = json.loads(line)
    init = json.loads(handshake)
    require(init["id"] == 1 and "result" in init and reply["id"] == 2, "MCP framing error.")
    result = reply["result"]
    item, = result["content"]
    size = len(item["text"].encode())
    require(size <= LIMIT, "Oversize payload.")
    point = {"cold_ms": round((end - start) / 1e6, 3),
             "handshake_ms": round((ready - start) / 1e6, 3),
             "read_ms": round((end - ready) / 1e6, 3),
             "tool_bytes": size, "wire_bytes": len(line)}
    if result["isError"]:
        # The server reports unavailable for several causes, including its 5s timeout.
        point["error"] = item["text"]
        return point
    value = json.loads(item["text"])
    if case == "scoped":
        require(value == oracle, "Incorrect filtered snapshot.")
    else:
        require(value["scope"] == "all" and not value.get("search_incomplete"), "Coverage gap.")
        if case == "directory":
            ids = [project(i) for i in range(1, 1025)]
            require(value["too_large"] and value["project_ids"] == ids
                    and value["next_after_project"] == ids[-1] and "projects" not in value,
                    "Directory order, coverage or continuation changed.")
        else:
            require(value["projects"] == ([oracle] if case == "hit" else [])
                    and "project_ids" not in value, "Wrong hit, citation, revision or miss.")
    return point


def trial(binaries, count, start):
    calls = []
    with LAB["scratch_database"]() as db:
        env = LAB["environment"](db)
        term, oracle = seed(binaries["baseline"], db, env, count)
        # Apply any additive schema updates to the same scratch data before timing.
        subprocess.run([binaries["candidate"], "init"], check=True, env=env,
                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, timeout=20)
        runs = [("hit", {"query": term})] * 3
        if count == 6000:
            runs += [("miss", {"query": "AbsentRiverDB"}),
                     ("scoped", {"query": term, "project": project(count)}),
                     ("directory", {})]
        for index, (case, args) in enumerate(runs):
            order = list(binaries)
            if (start + index) % 2:
                order.reverse()
            for name in order:
                point = sample(binaries[name], env, args, case, oracle)
                calls.append({"variant": name, "case": case, **point})
                print(count, name, case, point["cold_ms"], point.get("error", "ok"),
                      file=sys.stderr, flush=True)
    summary = {}
    for name in binaries:
        hits = [p for p in calls if p["variant"] == name and p["case"] == "hit"]
        ok = [p for p in hits if "error" not in p]
        median = {key: statistics.median(p[key] for p in ok)
                  for key in ("cold_ms", "handshake_ms", "read_ms", "tool_bytes", "wire_bytes")} if ok else None
        summary[name] = {"hits": len(ok), "errors": len(hits) - len(ok), "success_median": median}
    return {"groups": count, "hit_summary": summary, "calls_in_order": calls}


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    LAB["verify_server"]()
    with tempfile.TemporaryDirectory(dir=LAB["LOCAL"]) as temp:
        binaries = {name: Path(shutil.copy2(path, Path(temp) / name))
                    for name, path in vars(args).items()}
        digests = {name: hashlib.sha256(path.read_bytes()).hexdigest()
                   for name, path in binaries.items()}
        require(len(set(digests.values())) == 2, "Expected two different reader binaries.")
        report = {"binary_sha256": digests,
                  "postgres": LAB["query"]("SHOW server_version").decode().strip(),
                  "trials": [trial(binaries, size, i) for i, size in enumerate(SIZES)]}
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
