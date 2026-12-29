"""Replay each distinct input with the stronger verifier and test a lost acknowledgment.

Run after building the Rust binary. Uses the same dependencies as run_local.py.
The output file holds correctness observations, separate from speed results.
"""

import argparse
import csv
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

import psycopg
from psycopg.errors import UniqueViolation

from bench import run_db, timed
from cases import HERE, N, generate, verify
from run_local import local_cluster
from summarize import collect


def check_live(db, folder, language):
    dataset = generate(folder / language, "replay", 8)
    expected = dataset["expected"]
    timed(db, folder / language, "replay", 8, language)
    verify(db, expected)
    mutations = {
        "stale_current": (
            "current",
            "UPDATE gm27_current SET revision=1 WHERE key_id=1",
        ),
        "lost_receipt": (
            "receipts",
            "DELETE FROM gm27_attempt WHERE writer_id=0 AND seq=0",
        ),
        "lost_history": (
            "evidence",
            "DELETE FROM gm27_evidence WHERE source_id=1 AND revision=1",
        ),
        "wrong_json_type": (
            "evidence",
            """UPDATE gm27_evidence
            SET payload=jsonb_set(payload,'{revision}','true'::jsonb)
            WHERE source_id=1 AND revision=1""",
        ),
    }
    caught = []
    for name, (detail, statement) in mutations.items():
        with db.transaction(force_rollback=True):
            if db.execute(statement).rowcount != 1:
                raise RuntimeError("Test failed to change exactly one row")
            try:
                verify(db, expected)
            except RuntimeError as error:
                if detail not in str(error):
                    raise
                caught.append(name)
            else:
                raise RuntimeError(f"Missed a planted fault: {name}")
        verify(db, expected)

    # Replay the very same request through the same SQL after it committed.
    # A client that lost the original response cannot tell by itself if it committed.
    first = (folder / language / "0.tsv").read_text().splitlines()[0].split("\t", 5)
    request = (*map(int, first[:5]), first[5])
    try:
        with psycopg.RawCursor(db) as cur:
            cur.execute((folder / language / "write.sql").read_text(), request)
            outcome = {"acknowledgment": cur.fetchone()[0]}
    except UniqueViolation as e:
        if e.diag.constraint_name != "gm27_attempt_pkey":
            raise
        outcome = {"sqlstate": e.sqlstate, "constraint": e.diag.constraint_name}
    after = verify(db, expected)
    # Same source revision, different text and a new receipt identifier.
    original = json.loads(request[5])
    altered = {**original, "evidence": "The project lead chose a different database."}
    with db.transaction(force_rollback=True):
        with psycopg.RawCursor(db) as cur:
            cur.execute(
                (folder / language / "write.sql").read_text(),
                (request[0], 8, *request[2:5], json.dumps(altered)),
            )
            reply = cur.fetchone()[0]
        retained = db.execute(
            "SELECT payload FROM gm27_evidence WHERE source_id=%s AND revision=%s",
            request[2:4],
        ).fetchone()[0]
        collision = {
            "sql_reply": reply,
            "original_retained": retained == original,
            "different_text_stored": retained == altered,
            "receipt_added": db.execute(
                "SELECT count(*) FROM gm27_attempt WHERE writer_id=%s AND seq=8",
                (request[0],),
            ).fetchone()[0]
            == 1,
        }
    verify(db, expected)
    mapped_dir = folder / (language + "-mapped")
    mapped = generate(mapped_dir, "mapped", 8)
    timed(db, mapped_dir, "mapped", 8, language)
    mapping = verify(db, mapped["expected"])
    if (mapping["checked_evidence"], mapping["checked_current"]) != (160, 80):
        raise RuntimeError("Multiple sources were not verified")
    return {
        "initial_client": language,
        "caught": caught,
        "retry_via": "same SQL, psycopg RawCursor",
        "retry": outcome,
        "after_retry": after,
        "same_source_revision_different_content": collision,
        "distinct_sources_for_one_key": mapping,
    }


def recheck(root):
    # One pair for every original workload, setup and input size. No speed conclusions.
    with (HERE / "results" / "trials.csv").open(newline="") as fp:
        original = list(csv.DictReader(fp))

    def key(t):
        return (
            t["scenario"],
            t["lang"],
            int(t["rows"]),
            t["sha"],
            t["python_json"],
            t["rust_json"],
            "processes" if t.get("blocked_inserts") else "service",
        )

    wanted = {key(t) for t in original}
    observed = []

    def run(name, program, cases, *args):
        subprocess.run(
            [sys.executable, program, root / name, "--rounds", "1", *args],
            cwd=HERE,
            check=True,
        )
        trials, _ = collect(root / name, 1, cases)
        for t in trials:
            if key(t) not in wanted:
                raise RuntimeError(
                    "Fixture or runtime configuration differs from the measured runs"
                )
            observed.append(t)

    all_cases = ("independent", "contended", "replay", "transcript")
    rows = ("--rows", "1500", "1000", "2000", "750")
    run("agents", "swarm.py", all_cases, "--rows", "600", "--launch-local")
    run("measured", "bench.py", all_cases, *rows)
    for name, mode in (("fast", "value"), ("typed", "typed")):
        run(
            name,
            "bench.py",
            ("transcript",),
            *rows,
            "--only",
            "transcript",
            "--python-json",
            "orjson",
            "--rust-json",
            mode,
        )
    run(
        "longer",
        "swarm.py",
        all_cases[:2],
        "--launch-local",
        "--rows",
        "10000",
        "--cases",
        *all_cases[:2],
    )
    if {key(t) for t in observed} != wanted or len(observed) != len(wanted):
        raise RuntimeError("Not all unique workloads ran exactly once")
    return {
        "distinct_trials": len(observed),
        "writers": N,
        "validated_receipts": sum(t["checked_receipts"] for t in observed),
        "trials": [
            {
                "client": t["lang"],
                "scenario": t["scenario"],
                "rows_per_writer": t["rows"],
                "input_sha256": t["sha"],
                "python_json": t["python_json"],
                "rust_json": t["rust_json"],
                "mode": key(t)[-1],
                "receipts": t["checked_receipts"],
                "evidence": t["checked_evidence"],
                "current": t["checked_current"],
            }
            for t in observed
        ],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--only-faults", action="store_true")
    config = parser.parse_args()
    if config.output.exists():
        parser.error("Choose a fresh output file")
    with tempfile.TemporaryDirectory(prefix="gm27-check-", dir="/tmp") as location:
        root = Path(location).resolve()
        with local_cluster(root) as env, patch.dict(os.environ, env, clear=True):
            with run_db(root) as db:
                results = {
                    "faults": [
                        check_live(db, root, lang) for lang in ("rust", "python")
                    ]
                }
                results["postgres"] = db.execute("SHOW server_version").fetchone()[0]
                print(results, flush=True)
            if not config.only_faults:
                results.update(recheck(root))
            with psycopg.connect(autocommit=True) as db:
                results["deadlocks"] = db.execute(
                    "SELECT deadlocks FROM pg_stat_database WHERE datname=current_database()"
                ).fetchone()[0]
    with config.output.open("x") as fp:
        print(json.dumps(results, indent=2), file=fp)
    print({k: v for k, v in results.items() if k != "trials"})


if __name__ == "__main__":
    main()
