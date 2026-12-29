"""Repeat the writer benchmark on a fresh socket-only PostgreSQL cluster.

Requires PostgreSQL bin/ on PATH, a release build in rust/target (or BENCH_RUST),
and the packages in requirements.txt. Run as an unprivileged Mac or Linux user.

From this directory with Python 3.14 and the Rust toolchain installed, run
    python3 -m venv .venv
    .venv/bin/python -m pip install -r requirements.txt
    cargo build --release --locked --manifest-path rust/Cargo.toml
    .venv/bin/python -m unittest test_checks
    .venv/bin/python run_local.py /tmp/gm27-smoke --quick
    .venv/bin/python run_local.py /tmp/gm27-full
    .venv/bin/python recheck.py /tmp/gm27-recheck.json

Each run needs a new output path. The private database goes away on exit.
The replica starts one writer per process without any model or agent service.
"""

import argparse
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

HERE = Path(__file__).resolve().parent


@contextmanager
def local_cluster(root):
    socket = root / "sock"
    socket.mkdir(mode=0o700)
    data = root / "cluster"
    (root / ".gm27-writer-benchmark").touch(exist_ok=False)
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PG", "BENCH_"))}
    env.update(
        PGHOST=str(socket),
        PGPORT="57287",
        PGUSER="bench",
        PGDATABASE="gm27_writers",
        PYTHONDONTWRITEBYTECODE="1",
        BENCH_RUST=str(
            Path(
                os.environ.get("BENCH_RUST", HERE / "rust/target/release/memory-writer")
            ).resolve()
        ),
    )
    if not os.access(env["BENCH_RUST"], os.X_OK):
        raise FileNotFoundError(
            "Build the Rust writer with cargo build --release --locked --manifest-path rust/Cargo.toml"
        )
    subprocess.run(
        [
            "initdb",
            "-D",
            data,
            "--username=bench",
            "--locale=C",
            "--encoding=UTF8",
            "--auth-local=trust",
            "--auth-host=reject",
            "--no-instructions",
        ],
        env=env,
        check=True,
    )
    settings = [
        "shared_buffers=128MB",
        "max_connections=48",
        "checkpoint_timeout=30min",
        "max_wal_size=2GB",
        "autovacuum=off",
        "jit=off",
        "timezone=UTC",
        "fsync=on",
        "full_page_writes=on",
        "synchronous_commit=on",
    ]
    command = ["postgres", "-D", data, "-k", socket, "-p", env["PGPORT"], "-h", ""]
    for setting in settings:
        command += ["-c", setting]
    server = subprocess.Popen(command, env=env, start_new_session=True)
    try:
        stop = time.monotonic() + 30
        while subprocess.run(
            ["pg_isready", "-q", "-d", "postgres"], env=env, check=False
        ).returncode:
            if server.poll() is not None or time.monotonic() > stop:
                raise RuntimeError("Private PostgreSQL server failed to start")
            time.sleep(0.1)
        subprocess.run(["createdb", env["PGDATABASE"]], env=env, check=True)
        yield env
    finally:
        if server.poll() is None:
            server.send_signal(signal.SIGINT)
            server.wait()
        if server.returncode:
            raise RuntimeError(
                f"Private PostgreSQL server exited with status {server.returncode}"
            )


def run(root, out, quick, env):
    def command(*args):
        subprocess.run(args, env=env, check=True, cwd=HERE)

    def check():
        command("psql", "-X", "-v", "ON_ERROR_STOP=1", "-c", "CHECKPOINT")

    def trial(name, program, rounds, *extra, suffix=""):
        check()
        command(sys.executable, program, root / name, "--rounds", str(rounds), *extra)
        sets.append(f"{root / name}:{rounds}{suffix}")

    sets = []
    rounds = 2 if quick else 12
    rows = ["100"] * 4 if quick else ["1500", "1000", "2000", "750"]
    trial("measured", "bench.py", rounds, "--rows", *rows)
    trial(
        "agents",
        "swarm.py",
        2 if quick else 6,
        "--rows",
        "80" if quick else "600",
        "--launch-local",
    )
    trial("confirm", "bench.py", rounds, "--rows", *rows)
    for name, kind in [("fast", "value"), ("typed", "typed")]:
        trial(
            name,
            "bench.py",
            rounds,
            "--only",
            "transcript",
            "--rows",
            *rows,
            "--python-json",
            "orjson",
            "--rust-json",
            kind,
            suffix=":transcript",
        )
    trial(
        "longer",
        "swarm.py",
        2 if quick else 4,
        "--rows",
        "120" if quick else "10000",
        "--cases",
        "independent",
        "contended",
        "--launch-local",
        suffix=":independent:contended",
    )
    command(sys.executable, "summarize.py", out, *sets)
    shutil.copyfile(root / "measured" / "server.json", out / "server.json")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "out", type=Path, help="New folder for the CSV results and server settings"
    )
    parser.add_argument(
        "--quick",
        action="store_true",
        help="Exercise every workload with short trials for verification",
    )
    args = parser.parse_args()
    out = args.out.resolve()
    if out.exists():
        parser.error("Use a new output folder so earlier observations are preserved")
    with tempfile.TemporaryDirectory(prefix="gm27-", dir="/tmp") as folder:
        root = Path(folder).resolve()
        with local_cluster(root) as env:
            run(root, out, args.quick, env)


if __name__ == "__main__":
    main()
