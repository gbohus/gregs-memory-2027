"""Coordinate 20 independent processes. Start one lane per agent.
A second gate proves all INSERTs overlap before measuring from the controller.
"""

import argparse
import itertools
import math
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from bench import GATE, PROGRAMS, client_env, emit, gate, run_db, unlock
from cases import SCENARIOS, N, generate, verify


def phases(rounds, cases=SCENARIOS):
    for rep in range(rounds + 1):
        for j in range(len(cases)):
            case = cases[(j + rep) % len(cases)]
            langs = (
                ["rust", "python"]
                if (SCENARIOS.index(case) + rep) % 2
                else ["python", "rust"]
            )
            for pos, lang in enumerate(langs):
                yield rep, pos, case, lang, f"{rep:02}-{case}-{lang}"


def wait_for(fn, timeout, detail, interval=0.01):
    deadline = time.monotonic() + timeout
    while not fn():
        if time.monotonic() > deadline:
            raise TimeoutError(detail)
        time.sleep(interval)


def lane(folder, rounds, writer, cases=SCENARIOS):
    if writer not in range(N):
        raise ValueError("expected a lane from 0 to 19")
    for rep, pos, case, lang, phase in phases(rounds, cases):
        d = folder / phase
        wait_for(
            lambda d=d: (d / "ready").exists() or (folder / "failed").exists(),
            900,
            phase,
            0.05,
        )
        if (folder / "failed").exists():
            raise RuntimeError("Controller aborted")
        child = subprocess.run(
            PROGRAMS[lang],
            check=True,
            timeout=900,
            env=client_env(d, lang, [writer], case == "transcript"),
        )
        (d / f"{writer}.done").touch(exist_ok=False)
        print(writer, phase, child.returncode, flush=True)


def per_process_stats(d, rows):
    times = []
    cpu = 0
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
            raise ValueError("invalid timing data")
        # The first write waited behind the demonstration lock. Exclude it from quantiles.
        times.extend((e - s) / 1e6 for s, e in lane[1:])
        start, end = map(int, (d / f"{w}.cpu").read_text().split())
        cpu += end - start
    times.sort()
    return dict(
        cpu_us=cpu / (N * rows * 1000),
        **{
            f"p{q}_ms": times[math.ceil(len(times) * q / 100) - 1] for q in (50, 95, 99)
        },
    )


def control(folder, rounds, rows, cases=SCENARIOS):
    with run_db(folder) as db:
        data = {}
        for rep, pos, case, lang, phase in phases(rounds, cases):
            n = rows if rep else 30
            src = folder / (case + ("-warm" if not rep else ""))
            if src not in data:
                data[src] = generate(src, case, n)
            d = folder / phase
            d.mkdir()
            for f in src.iterdir():
                (d / f.name).symlink_to(f)
            db.execute("TRUNCATE gm27_attempt,gm27_evidence,gm27_current")
            db.execute("SELECT pg_advisory_lock(%s)", (GATE,))
            (d / "ready").touch()
            print("Prepared", phase, flush=True)
            ready = gate(db, lang, 720 if not rep and pos == 0 else 90)

            def waiting_inserts():
                return db.execute("""SELECT count(DISTINCT pid) FROM pg_locks
                WHERE relation='gm27_attempt'::regclass AND NOT granted
                AND mode='RowExclusiveLock' AND database=(SELECT oid FROM pg_database
                WHERE datname=current_database())""").fetchone()[0]

            with db.transaction():
                db.execute("LOCK TABLE gm27_attempt IN ACCESS EXCLUSIVE MODE")
                unlock(db)
                wait_for(lambda: waiting_inserts() == N, 15, "20 simultaneous inserts")
                pending = waiting_inserts()
                t0 = time.perf_counter_ns()

            def open_sessions():
                return db.execute(
                    """SELECT count(*) FROM pg_locks WHERE locktype='advisory'
                  AND objid=%s AND mode='ShareLock' AND granted""",
                    (GATE,),
                ).fetchone()[0]

            wait_for(lambda: open_sessions() == 0, 120, "all sessions to close", 0.002)
            dt = (time.perf_counter_ns() - t0) / 1e9
            wait_for(
                lambda d=d: all((d / f"{w}.done").exists() for w in range(N)),
                30,
                "processes to exit",
            )
            checks = verify(db, data[src]["expected"])
            stats = per_process_stats(d, n)
            emit(
                folder / "trials.jsonl",
                dict(
                    rep=rep,
                    position=pos,
                    scenario=case,
                    lang=lang,
                    rows=n,
                    writers=N,
                    sha=data[src]["sha"],
                    waiting=ready,
                    blocked_inserts=pending,
                    seconds=dt,
                    rps=N * n / dt,
                    **checks,
                    **stats,
                ),
            )


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("out", type=Path)
    p.add_argument("--rounds", type=int, default=4)
    p.add_argument("--rows", type=int, default=600)
    p.add_argument("--lane", type=int)
    p.add_argument("--cases", nargs="+", choices=SCENARIOS, default=SCENARIOS)
    p.add_argument(
        "--launch-local",
        action="store_true",
        help="Start the same 20 processes without separate agents",
    )
    a = p.parse_args()
    folder = a.out.resolve()
    if len(set(a.cases)) != len(a.cases) or a.rows < 2 or a.rounds < 1:
        p.error(
            "Need distinct cases, two or more requests per writer and positive rounds"
        )
    if a.lane is None:
        folder.mkdir(parents=True, exist_ok=False)
        with ThreadPoolExecutor(max_workers=N) as workers:
            jobs = []
            if a.launch_local:
                jobs = [
                    workers.submit(lane, folder, a.rounds, w, a.cases) for w in range(N)
                ]
            try:
                control(folder, a.rounds, a.rows, a.cases)
                for job in jobs:
                    job.result()
            except BaseException:
                (folder / "failed").touch()
                raise
    else:
        lane(folder, a.rounds, a.lane, a.cases)
