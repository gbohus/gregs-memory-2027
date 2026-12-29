"""Mac/Linux benchmark controller. Use an isolated local, disposable PostgreSQL cluster."""

import argparse
import itertools
import json
import math
import os
import platform
import subprocess
import sys
import time
from contextlib import contextmanager
from pathlib import Path

import asyncpg
import psycopg

from cases import HERE, SCENARIOS, N, generate, verify

GATE = 27182027
DURABLE = ("fsync", "synchronous_commit", "full_page_writes")
PROGRAMS = {
    "rust": [
        os.environ.get("BENCH_RUST", str(HERE / "rust/target/release/memory-writer"))
    ],
    "python": [sys.executable, "-B", str(HERE / "python_client.py")],
}


def emit(file, event):
    with file.open("a") as fp:
        print(json.dumps(event), file=fp)
    print(
        {
            k: (round(v, 3) if isinstance(v, float) else v)
            for k, v in event.items()
            if k
            in (
                "scenario",
                "rep",
                "lang",
                "rps",
                "p95_ms",
                "cpu_us",
                "peak_mib",
                "waiting",
                "max_active",
                "checked_receipts",
            )
        },
        flush=True,
    )


def connect():
    if os.environ["PGDATABASE"] != "gm27_writers" or not os.environ[
        "PGHOST"
    ].startswith("/"):
        raise ValueError(
            "Use an isolated Unix socket and disposable gm27_writers database"
        )
    root = Path(os.environ["PGHOST"]).resolve().parent
    if not (root / ".gm27-writer-benchmark").is_file() or (root.stat().st_mode & 0o077):
        raise ValueError("Expected a private cluster from run_local.py")
    db = psycopg.connect(autocommit=True, application_name="writer_bench_controller")
    where = db.execute(
        "select current_database(), inet_server_addr(), current_setting('data_directory')"
    ).fetchone()
    if where != ("gm27_writers", None, str(root / "cluster")):
        db.close()
        raise ValueError("Incorrect connection")
    return db


@contextmanager
def run_db(folder):
    with connect() as db:
        if not db.execute("select pg_try_advisory_lock(27182028)").fetchone()[0]:
            raise RuntimeError("another benchmark is running")
        info = {
            k: db.execute(f"SHOW {k}").fetchone()[0]
            for k in (
                *DURABLE,
                "server_version",
                "wal_sync_method",
                "shared_buffers",
                "max_wal_size",
                "autovacuum",
                "checkpoint_timeout",
                "jit",
            )
        }
        if not all(info[k] == "on" for k in DURABLE):
            raise RuntimeError("Durability settings are off")
        # The schema exists only for this benchmark within a dedicated sandbox database.
        info.update(
            python=platform.python_version(),
            asyncpg=asyncpg.__version__,
            machine=platform.machine(),
        )
        print(info, flush=True)
        (folder / "server.json").write_text(json.dumps(info, indent=2))
        # run_local.py creates a new cluster and reuses these tables between trial sets.
        db.execute(
            (HERE / "schema.sql")
            .read_text()
            .replace("CREATE TABLE ", "CREATE TABLE IF NOT EXISTS ")
        )
        yield db


def gate(db, lang, seconds, process=None):
    deadline = time.monotonic() + seconds
    goal = {f"gm27-{lang}-{w}" for w in range(N)}
    while time.monotonic() < deadline:
        active = {
            r[0]
            for r in db.execute(
                """SELECT a.application_name
          FROM pg_locks l JOIN pg_stat_activity a USING(pid)
          WHERE l.locktype='advisory' AND l.objid=%s AND NOT l.granted AND l.mode='ShareLock'
          AND a.datname=current_database()""",
                (GATE,),
            )
        }
        if goal == active:
            return len(active)
        if process and process.poll() is not None:
            raise RuntimeError(f"client exited before gate, code {process.returncode}")
        time.sleep(0.01 if process else 0.2)
    raise TimeoutError(f"gate missing {goal - active}")


def unlock(db):
    if not db.execute("SELECT pg_advisory_unlock(%s)", (GATE,)).fetchone()[0]:
        raise RuntimeError("gate not held")


def client_env(d, lang, ids, transform):
    return dict(
        os.environ,
        BENCH_DIR=str(d),
        BENCH_LANG=lang,
        BENCH_WORKERS=",".join(map(str, ids)),
        BENCH_TRANSFORM="1" if transform else "0",
    )


def score(d, rows):
    times = []
    cpu = []
    for w in range(N):
        lane = [
            tuple(map(int, ln.split()))
            for ln in (d / f"{w}.timings.tsv").read_text().splitlines()
        ]
        if (
            len(lane) != rows
            or any(e < s for s, e in lane)
            or any(a[1] > b[0] for a, b in itertools.pairwise(lane))
        ):
            raise ValueError("bad per-writer timing")
        times.extend(lane)
        cpu.append(tuple(map(int, (d / f"{w}.cpu").read_text().split())))
    ns = max(e for s, e in times) - min(s for s, e in times)
    delays = sorted((e - s) / 1e6 for s, e in times)
    points = sorted(
        (moment, delta) for s, e in times for moment, delta in ((s, 1), (e, -1))
    )
    pending = peak = at20 = 0
    prev = points[0][0]
    for t, delta in points:
        if pending == N:
            at20 += t - prev
        prev = t
        pending += delta
        peak = max(pending, peak)
    if peak != N:
        raise RuntimeError("all requests did not overlap")
    elapsed_cpu = max(e for s, e in cpu) - min(s for s, e in cpu)
    return dict(
        cpu_us=elapsed_cpu / (len(times) * 1000),
        seconds=ns / 1e9,
        rps=len(times) * 1e9 / ns,
        peak_inflight=peak,
        pct_all_inflight=100 * at20 / ns,
        **{
            f"p{q}_ms": delays[math.ceil(len(times) * q / 100) - 1]
            for q in (50, 95, 99)
        },
    )


def timed(db, d, scenario, rows, lang):
    for w in range(N):
        (d / f"{w}.timings.tsv").unlink(missing_ok=True)
    db.execute("TRUNCATE gm27_attempt,gm27_evidence,gm27_current")
    db.execute("SELECT pg_advisory_lock(%s)", (GATE,))
    child = subprocess.Popen(
        PROGRAMS[lang], env=client_env(d, lang, range(N), scenario == "transcript")
    )
    try:
        ready = gate(db, lang, 20, child)
        unlock(db)
        started = time.monotonic()
        samples = []
        while True:
            pid, status, ru = os.wait4(child.pid, os.WNOHANG)
            if pid:
                child.returncode = os.waitstatus_to_exitcode(status)
                if child.returncode:
                    raise RuntimeError(f"{lang} failed with {child.returncode}")
                break
            if time.monotonic() - started > 180:
                raise TimeoutError("trial > 180s")
            samples.append(
                db.execute("""SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()
              AND state='active' AND application_name LIKE 'gm27-%' AND query LIKE '%%INSERT INTO gm27_attempt%%'""").fetchone()[
                    0
                ]
            )
            time.sleep(0.02)
    finally:
        if child.returncode is None:
            child.kill()
            child.wait()
    # wait4 includes startup and teardown, unlike the per-request clocks.
    return dict(
        waiting=ready,
        max_active=max(samples, default=0),
        polls=len(samples),
        incl_setup_cpu_us=(ru.ru_utime + ru.ru_stime) * 1e6 / (N * rows),
        peak_mib=ru.ru_maxrss / (1048576 if sys.platform == "darwin" else 1024),
        **score(d, rows),
    )


def main():
    p = argparse.ArgumentParser()
    p.add_argument("out", type=Path)
    p.add_argument("--rounds", type=int, default=8)
    p.add_argument("--rows", type=int, nargs=4, default=[500, 150, 500, 400])
    p.add_argument("--only", choices=SCENARIOS)
    p.add_argument("--python-json", choices=["stdlib", "orjson"], default="stdlib")
    p.add_argument("--rust-json", choices=["value", "typed"], default="value")
    args = p.parse_args()
    if args.rounds < 1 or min(args.rows) < 1:
        p.error("Need positive trials and rows")
    os.environ["BENCH_PY_JSON"] = args.python_json
    os.environ["BENCH_RUST_JSON"] = args.rust_json
    folder = args.out.resolve()
    folder.mkdir(parents=True, exist_ok=False)
    config = dict(zip(SCENARIOS, args.rows))
    cache = {}
    with run_db(folder) as db:
        for rep in range(args.rounds + 1):
            order = [args.only] if args.only else list(SCENARIOS)
            order = order[rep % 4 :] + order[: rep % 4]
            for scenario in order:
                rows = config[scenario] if rep else min(60, config[scenario])
                d = folder / (scenario + ("-warm" if not rep else ""))
                if not d.exists():
                    data = generate(d, scenario, rows)
                else:
                    # Regenerate the independent answers only once per scenario.
                    data = cache[scenario]
                if rep == 1:
                    cache[scenario] = data
                langs = (
                    ["python", "rust"]
                    if (rep + SCENARIOS.index(scenario)) % 2
                    else ["rust", "python"]
                )
                for pos, lang in enumerate(langs):
                    result = timed(db, d, scenario, rows, lang)
                    checks = verify(db, data["expected"])
                    emit(
                        folder / "trials.jsonl",
                        dict(
                            rep=rep,
                            position=pos,
                            scenario=scenario,
                            lang=lang,
                            rows=rows,
                            writers=N,
                            sha=data["sha"],
                            payload_bytes=data["payload_bytes"],
                            python_json=args.python_json,
                            rust_json=args.rust_json,
                            **checks,
                            **result,
                        ),
                    )
                if not rep:
                    del data


if __name__ == "__main__":
    main()
