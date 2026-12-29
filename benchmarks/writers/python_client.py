"""One asyncpg connection per writer, with a PostgreSQL start gate."""

import asyncio
import json
import os
from pathlib import Path
from time import perf_counter_ns, process_time_ns

import asyncpg

if os.environ.get("BENCH_PY_JSON", "stdlib") == "orjson":
    import orjson

    parse = orjson.loads

    def encode(selected):
        return orjson.dumps(selected).decode("utf-8")
else:
    parse = json.loads

    def encode(selected):
        return json.dumps(selected, ensure_ascii=False, separators=(",", ":"))


def load_rows(directory, writer):
    rows = []
    with (directory / f"{writer}.tsv").open(encoding="utf-8") as source:
        for line in source:
            fields = line.removesuffix("\n").split("\t", 5)
            if len(fields) != 6:
                raise ValueError("Invalid input column count")
            row = (*map(int, fields[:5]), fields[5])
            if row[0] != writer:
                raise ValueError("Input writer mismatch")
            rows.append(row)
    if not rows:
        raise ValueError("Empty workload")
    return rows


def select_segments(payload):
    selected = [
        {"speaker": segment["speaker"], "text": segment["text"]}
        for segment in parse(payload)["segments"]
        if segment["confidence"] >= 80 and segment["withdrawn"] is False
    ]
    return encode(selected)


async def write_rows(writer, rows, sql, settings, connections, transform):
    timings = []
    conn = await asyncpg.connect(
        **settings, server_settings={"application_name": f"gm27-python-{writer}"}
    )
    connections.append(conn)
    statement = await conn.prepare(sql)
    # Finish the protocol cycle after prepare so no relation locks cross the gate.
    await conn.execute("SELECT 1")
    # The controller releases the exclusive lock after observing every waiter.
    # Keep the shared session lock until all local writers have finished.
    await conn.execute("SELECT pg_advisory_lock_shared(27182027::bigint)")
    cpu0 = process_time_ns()
    for row in rows:
        start = perf_counter_ns()
        if transform:
            row = (*row[:5], select_segments(row[5]))
        result = await statement.fetchval(*row)
        end = perf_counter_ns()
        if result != 1:
            raise RuntimeError("Unexpected write response")
        timings.append((start, end))
    return timings, cpu0, process_time_ns()


async def main():
    directory = Path(os.environ["BENCH_DIR"])
    host = os.environ["PGHOST"]
    if not directory.is_absolute() or not Path(host).is_absolute():
        raise ValueError("Expected absolute trial and socket directories")
    settings = {
        "host": host,
        "port": int(os.environ["PGPORT"]),
        "user": os.environ["PGUSER"],
        "database": os.environ["PGDATABASE"],
        "ssl": False,
        "timeout": 240,
    }
    writers = [int(s) for s in os.environ["BENCH_WORKERS"].split(",")]
    if min(writers) < 0 or len(writers) != len(set(writers)):
        raise ValueError("Invalid writer IDs")
    sql = (directory / "write.sql").read_text(encoding="utf-8")
    workloads = {w: load_rows(directory, w) for w in writers}
    transform = os.environ.get("BENCH_TRANSFORM") == "1"
    connections = []
    try:
        async with asyncio.TaskGroup() as group:
            tasks = {
                w: group.create_task(
                    write_rows(w, rows, sql, settings, connections, transform)
                )
                for w, rows in workloads.items()
            }
    finally:
        await asyncio.gather(*(conn.close() for conn in connections))

    for writer, task in tasks.items():
        timings, cpu0, cpu1 = task.result()
        (directory / f"{writer}.cpu").write_text(f"{cpu0} {cpu1}")
        with (directory / f"{writer}.timings.tsv").open(
            "w", encoding="utf-8"
        ) as output:
            output.writelines(f"{start}\t{end}\n" for start, end in timings)


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except (
        ExceptionGroup,
        OSError,
        ValueError,
        RuntimeError,
        asyncpg.PostgresError,
    ) as error:
        # A server exception can contain user data. Report only its class and code.
        while isinstance(error, ExceptionGroup):
            error = error.exceptions[0]
        code = getattr(error, "sqlstate", None)
        raise SystemExit(
            f"Python writer failed: {type(error).__name__} {code or ''}"
        ) from None
