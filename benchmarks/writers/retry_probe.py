"""An isolated alternative to the benchmark SQL, checked for correctness only.

Run python retry_probe.py NEW_OUTPUT.json with the setup described in run_local.py.
"""

import argparse
import json
import os
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Barrier
from unittest.mock import patch

import psycopg

from bench import run_db, timed
from cases import HERE, N, generate, verify
from run_local import local_cluster

CALL = "SELECT gm27_retry_probe($1::int4,$2::int4,$3::int4,$4::int4,$5::int4,$6::text::jsonb)"


def send(db, request):
    with psycopg.RawCursor(db) as cur:
        cur.execute(CALL, request)
        result = cur.fetchone()[0]
        if result != 1:
            raise RuntimeError("missing acknowledgment")
        return result


def client_check(db, root, lang):
    size = 100
    folder = root / lang
    fixture = generate(folder, "replay", size)
    (folder / "write.sql").write_text(CALL)
    for i in range(N):
        lane = folder / f"{i}.tsv"
        payload = lane.read_bytes()
        lane.write_bytes(payload + payload)
    result = timed(db, folder, "replay", size * 2, lang)
    checks = verify(db, fixture["expected"])
    row = (folder / "0.tsv").read_text().splitlines()[0].split("\t", 5)
    request = (*map(int, row[:5]), row[5])
    send(db, request)
    changed = json.dumps({**json.loads(row[5]), "evidence": "Conflicting report."})
    probes = {
        "changed_request": ((*request[:5], changed), "P2701"),
        "changed_source": ((0, size, *request[2:5], changed), "P2702"),
    }
    conflicts = {}
    for label, (attempt, expected_code) in probes.items():
        try:
            send(db, attempt)
        except psycopg.Error as error:
            if error.sqlstate != expected_code:
                raise
            conflicts[label] = error.sqlstate
        else:
            raise RuntimeError("Unexpectedly acknowledged conflicting evidence")
        verify(db, fixture["expected"])
    return dict(
        client=lang,
        acknowledged_in_client=N * size * 2,
        peak_inflight=result["peak_inflight"],
        exact_retry_acknowledged=True,
        rejected=conflicts,
        **checks,
    )


def race(db, conflict):
    db.execute("TRUNCATE gm27_attempt,gm27_evidence,gm27_current")
    gate = Barrier(N, timeout=20)

    def retry(worker):
        with psycopg.connect(autocommit=True) as conn:
            pid = conn.info.backend_pid
            content = "A" if not conflict or worker % 2 == 0 else "B"
            gate.wait()
            try:
                send(conn, (5, 1, 300, 7, 400, json.dumps({"value": content})))
                return pid, content, "ok"
            except psycopg.Error as error:
                if error.sqlstate != "P2701":
                    raise
                return pid, content, error.sqlstate

    with ThreadPoolExecutor(max_workers=N) as threads:
        results = list(threads.map(retry, range(N)))
    saved = db.execute("SELECT payload->>'value' FROM gm27_evidence").fetchall()
    state = db.execute("""SELECT (SELECT count(*) FROM gm27_attempt),
        (SELECT count(*) FROM gm27_current WHERE (key_id,source_id,revision)=(400,300,7)),
        (SELECT count(*) FROM gm27_current)""").fetchone()
    if len(saved) != 1 or state != (1, 1, 1) or len({x[0] for x in results}) != N:
        raise RuntimeError(
            "The race did not produce exactly one memory from 20 sessions"
        )
    if any(
        (status == "ok") != (content == saved[0][0]) for _, content, status in results
    ):
        raise RuntimeError(
            "A conflicting request was accepted or an identical retry rejected"
        )
    yes = sum(status == "ok" for _, _, status in results)
    return {
        "backends": N,
        "acknowledged": yes,
        "conflicts": N - yes,
        "receipts": state[0],
        "current": state[2],
        "evidence": len(saved),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    out = parser.parse_args().output
    if out.exists():
        parser.error("Choose a new output path")
    with tempfile.TemporaryDirectory(prefix="gm27-retry-", dir="/tmp") as tmp:
        root = Path(tmp).resolve()
        with (
            local_cluster(root) as env,
            patch.dict(os.environ, env, clear=True),
            run_db(root) as db,
        ):
            db.execute((HERE / "retry_probe.sql").read_text())
            results = {
                "purpose": "Isolated correctness probe, excluded from performance results",
                "isolation": db.execute("SHOW transaction_isolation").fetchone()[0],
                "postgres": db.execute("SHOW server_version").fetchone()[0],
                "clients": [
                    client_check(db, root, lang) for lang in ("rust", "python")
                ],
                "identical_request_race": race(db, False),
                "two_payloads_same_request_race": race(db, True),
            }
    with out.open("x") as fp:
        print(json.dumps(results, indent=2), file=fp)
    print(results)


if __name__ == "__main__":
    main()
