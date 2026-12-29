"""Fictional, deterministic workloads and an independent full-state comparison."""

import hashlib
import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
N = 20
SCENARIOS = ("independent", "contended", "replay", "transcript")


def event(scenario, w, i):
    k = i * N + w
    rev = 1
    if scenario == "contended":
        # A single versioned decision, received out of order by many writers.
        sid = key = 1
        rev = i * N + (w + i * 7) % N + 1
    elif scenario == "replay":
        # 19 relays of the same proposal and one higher revision per round.
        sid = key = i + 1
        rev = 1 + int(w == (7 * i) % N)
    elif scenario == "mapped":
        # Untimed control with two distinct sources per key and a common revision order.
        sid = 1_000_000 + k
        key = i * (N // 2) + w // 2 + 1
        rev = 1 + (w + i) % 2
    else:
        sid = key = k + 1
    if scenario == "transcript":
        segments, gold = [], []
        for j in range(64):
            speaker = ("Mina", "Zoë", "Lee", "Sam")[j % 4]
            words = f"Check the migration deadline for project {key}, item {j}."
            score = (k * 11 + j * 17) % 101
            withdrawn = (k + j) % 13 == 0
            segments.append(
                {
                    "speaker": speaker,
                    "text": words,
                    "confidence": score,
                    "withdrawn": withdrawn,
                }
            )
            if not withdrawn and score > 79:
                gold.append({"speaker": speaker, "text": words})
        return (w, i, sid, rev, key), {"segments": segments}, gold
    is_proposal = scenario == "replay" and rev == 1
    body = {
        "project": "Lantern",
        "subject": key,
        "revision": rev,
        "speaker": "assistant" if is_proposal else "project lead",
        "kind": "proposal" if is_proposal else "decision",
        "evidence": (
            "Consider Cedar."
            if is_proposal
            else "Use PostgreSQL. The memory engine is still open."
        ),
        "context": (
            "The agent needs to check what the lead actually said before updating the plan. "
            * 6
        ),
    }
    return (w, i, sid, rev, key), body, body


def generate(d, scenario, rows):
    assert scenario in (*SCENARIOS, "mapped")
    d.mkdir(parents=True, exist_ok=False)
    sql = (HERE / "write.sql").read_bytes()
    (d / "write.sql").write_bytes(sql)
    digest = hashlib.sha256(sql)
    receipts, evidence, current = [], {}, {}
    nbytes = 0
    for w in range(N):
        with (d / f"{w}.tsv").open("wb") as output:
            for i in range(rows):
                record, payload, gold = event(scenario, w, i)
                _, _, sid, rev, key = record
                encoded = json.dumps(
                    payload, ensure_ascii=False, separators=(",", ":")
                ).encode()
                nbytes += len(encoded)
                line = ("\t".join(map(str, record)) + "\t").encode() + encoded + b"\n"
                output.write(line)
                digest.update(line)
                receipts.append(record)
                evidence[sid, rev] = (key, gold)
                current[key] = max(current.get(key, (0, 0)), (rev, sid))
    return {
        "sha": digest.hexdigest(),
        "payload_bytes": nbytes,
        "expected": (receipts, evidence, current),
    }


def verify(db, expected):
    receipts, evidence, current = expected

    def check(name, actual, expected):
        if actual != expected:
            raise RuntimeError(
                f"{name} differs from expected, {len(actual)} vs {len(expected)} entries"
            )

    check(
        "receipts",
        db.execute(
            "SELECT writer_id,seq,source_id,revision,key_id FROM gm27_attempt ORDER BY 1,2"
        ).fetchall(),
        receipts,
    )
    pids = db.execute(
        "SELECT DISTINCT writer_id,backend FROM gm27_attempt ORDER BY 1"
    ).fetchall()
    if len(pids) != N or len({pid for _, pid in pids}) != N:
        raise RuntimeError("Each actor must submit every write via its own connection")
    # Verify uniqueness before looking up by key. A dict comprehension alone
    # would hide duplicate rows if a future schema lost its primary key.
    seen = set()
    for source, revision, key, data in db.execute("SELECT * FROM gm27_evidence"):
        identity = (source, revision)
        if identity in seen or identity not in evidence:
            raise RuntimeError("duplicate or unexpected evidence")
        seen.add(identity)
        expected_key, payload = evidence[identity]
        # Compare JSON types explicitly. Python considers True == 1.
        if key != expected_key or json.dumps(data, sort_keys=True) != json.dumps(
            payload, sort_keys=True
        ):
            raise RuntimeError("evidence payload or key differs from expected")
    if len(seen) != len(evidence):
        raise RuntimeError("missing evidence")

    seen.clear()
    for key, source, revision in db.execute("SELECT * FROM gm27_current"):
        if key in seen or current.get(key) != (revision, source):
            raise RuntimeError("duplicate, incorrect or unexpected current revision")
        seen.add(key)
    if len(seen) != len(current):
        raise RuntimeError("missing current revision")
    return {
        "checked_receipts": len(receipts),
        "checked_evidence": len(evidence),
        "checked_current": len(current),
        "writer_backends": len(pids),
    }
