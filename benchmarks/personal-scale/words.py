"""Compare literal and English word-form history lookup on frozen fictional messages.

Run python3 -B benchmarks/personal-scale/words.py with the lab up and gm built.
One fresh read-only MCP process per call, no model. Times include the handshake,
process shutdown and JSON decoding. Setup, scoring and source checks are untimed.
"""
from functools import partial
from hashlib import sha256
import json
from pathlib import Path
from statistics import median
import sys
from time import perf_counter_ns

from measure import capture, project

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from rehearse import LAB, gm, require
from rehearse_codex import mcp

# Frozen before running the matcher. Only the originals go into PostgreSQL.
SOURCES = {
    "a1": "I trimmed the branches above the driveway to keep them away from the power line.",
    "a2": "We chose rechargeable batteries for the trail cameras so we could reuse them next season.",
    "a3": "Please archive each signed waiver after the climbing class.",
    "a4": "I moved both shipments to the back entrance to keep the lobby clear.",
    "a5": "I organized the supply closet so volunteers could find spare blankets.",
    "a6": "I take the bus on weekends because parking near the market is expensive.",
    "a7": "We organized the donations by size so the shelter could distribute winter coats faster.",
    "a8": "The weekend train gets me to the market before the stalls open.",
    "a9": "We revised the waivers after the climbing instructor raised a safety concern.",
    "a10": "Please trim the hedges so drivers can see around the bend.",
    "a11": "We’re delaying the shipment because the loading dock flooded.",
    "a12": "I bought a disposable battery for the wall clock because it draws so little power.",
}

CASES = [
    ("delayed shipments", ["a11"]),
    ("trimmed hedge", ["a10"]),
    ("piano tuning", []),
    ("archiving waivers", ["a3"]),
    ("rechargeable battery", ["a2"]),
    ("organ donations", []),
    ("weekend buses", ["a6"]),
    ("bicycle helmets", []),
    ("organizing donations", ["a7"]),
]
FROZEN_SHA256 = "617197916b34cdadfc7f83dd28b8ac7d861a05508162331072ddd8fb7dff0fc9"
MODES = ("query", "words")
ROUNDS = 4


def check_fixture():
    original = {"items": [{"id": i, "text": t} for i, t in SOURCES.items()],
                "queries": [{"query": q, "want": ids} for q, ids in CASES]}
    normalized = json.dumps(original, ensure_ascii=False, sort_keys=True, separators=(",", ":"))
    require(sha256(normalized.encode()).hexdigest() == FROZEN_SHA256, "Fixture or labels changed.")


def lookup(db, mode, term):
    args = {mode: term}
    found = []
    elapsed = 0
    while True:
        start = perf_counter_ns()
        page = mcp(db, "trace_memory", **args)
        elapsed += perf_counter_ns() - start
        for row in page["matches"]:
            source = row["source_id"]
            require(row["project"] == project(1) and row["revision"] == 1
                    and row["text"] == SOURCES[source] and not row["incomplete"]
                    and source not in found, "Unexpected, incomplete or repeated source.")
            found.append(source)
        if not page["more"]:
            return sorted(found), round(elapsed / 1_000_000, 3)
        require(page["matches"], "Empty continuation page.")
        args["cursor"] = page["next_cursor"]


def compare(db):
    run = partial(gm, db)
    run("init")
    for source, text in SOURCES.items():
        capture(run, 1, source, text)
    require(run("worker", "--drain")["processed"] == len(SOURCES), "Incomplete fixture.")
    samples = {mode: [] for mode in MODES}
    rows = []
    for i, (term, want) in enumerate(CASES):
        row = {"term": term, "expected": want}
        for n in range(ROUNDS):
            for mode in (MODES if (n + i) % 2 == 0 else MODES[::-1]):
                ids, ms = lookup(db, mode, term)
                require(row.setdefault(mode, ids) == ids, f"Unstable result for {mode} {term}")
                samples[mode].append(ms)
        rows.append(row)

    totals = {}
    for mode in MODES:
        totals[mode] = {
            "hits": sum(len(set(r["expected"]) & set(r[mode])) for r in rows),
            "misses": sum(len(set(r["expected"]) - set(r[mode])) for r in rows),
            "false_positives": sum(len(set(r[mode]) - set(r["expected"])) for r in rows),
            "correct_empty": sum(not r["expected"] and not r[mode] for r in rows),
            "median_ms": round(median(samples[mode]), 3),
        }
    return {"totals": totals, "cases": rows, "samples_ms_in_case_order": samples}


if __name__ == "__main__":
    check_fixture()
    LAB["verify_server"]()
    binary = sha256(LAB["GM"].read_bytes()).hexdigest()
    with LAB["scratch_database"]() as database:
        report = compare(database)
        report["postgres"] = LAB["query"]("SHOW server_version", database).decode().strip()
    require(sha256(LAB["GM"].read_bytes()).hexdigest() == binary, "Binary changed during run.")
    report.update(fixture_sha256=FROZEN_SHA256, binary_sha256=binary, rounds=ROUNDS)
    print(json.dumps(report, indent=2))
