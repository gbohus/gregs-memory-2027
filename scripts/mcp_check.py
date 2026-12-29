"""Check the Codex launcher from an unrelated directory using a temporary database."""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from rehearse import LAB, gm, record, require

LAUNCHER = Path(__file__).resolve().with_name("lab")
READ_TOOLS = {"recall", "resume_task", "review_work", "trace_memory"}
# Only this test passes a database to main. Production ignores inherited
# connection settings and never exposes a database argument to the client.
DRIVER = """
import runpy, sys
db, sys.argv = sys.argv[1], sys.argv[2:]
runpy.run_path(sys.argv[0])["main"](mcp_database=db)
"""


def config(cwd, *options):
    raw = subprocess.check_output([LAUNCHER, "mcp-config", *options], cwd=cwd, timeout=10)
    # The launcher uses exactly the JSON-compatible subset of TOML.
    header, command, args = raw.decode().splitlines()
    require(header == "[mcp_servers.gregs_memory_2027_lab]"
            and command.startswith("command = ") and args.startswith("args = "),
            "Unexpected Codex entry.")
    path = json.loads(command.split(" = ", 1)[1])
    require(Path(path) == LAUNCHER, "Expected an absolute path to this launcher.")
    return [path, *json.loads(args.split(" = ", 1)[1])]


def client(cwd, database, invocation, frames=b""):
    require(database.startswith("gm27_test_"), "Expected a disposable database.")
    return subprocess.run(
        [sys.executable, "-B", "-c", DRIVER, database, *invocation],
        cwd=cwd, input=frames, capture_output=True, timeout=15,
        env=dict(os.environ, GM_DATABASE="wrong", PGDATABASE="wrong", PGHOST="/unused"),
    )


def recall(cwd, database, invocation, other, bound):
    def request(index, method, **params):
        return record(jsonrpc="2.0", id=index, method=method, params=params)

    frames = (
        request(1, "initialize", protocolVersion="2025-11-25", capabilities={},
                clientInfo={"name": "launcher-check", "version": "1"})
        + record(jsonrpc="2.0", method="notifications/initialized")
        + request(2, "tools/list")
        + request(3, "tools/call", name="recall", arguments={})
        + request(4, "tools/call", name="recall", arguments={"project": other})
    )
    result = client(cwd, database, invocation, frames)
    require(result.returncode == 0 and not result.stderr, "MCP startup or shutdown failed.")
    replies = list(map(json.loads, result.stdout.splitlines()))
    require([r["id"] for r in replies] == [1, 2, 3, 4]
            and all(r["jsonrpc"] == "2.0" and "result" in r for r in replies),
            "Expected four JSON-RPC responses and no extra stdout.")
    init, listing, full, narrowed = (r["result"] for r in replies)
    require(init["serverInfo"]["name"] == "greg-memory", "Connected to another server.")
    tools = listing["tools"]
    require({t["name"] for t in tools} == READ_TOOLS
            and all(t["annotations"]["readOnlyHint"] and
                    ("project" in t["inputSchema"]["properties"]) != bound for t in tools),
            "Incorrect tool list or scope.")
    require(not full["isError"] and narrowed["isError"] == bound,
            "Unexpected recall or scope override result.")
    if bound:
        require(other.encode() not in result.stdout, "A bound reader saw the other project.")
    else:
        require(json.loads(narrowed["content"][0]["text"])["project"] == other,
                "Optional project filter was ignored.")
    return json.loads(full["content"][0]["text"])


def check(cwd, db):
    invocation = config(cwd)
    require(invocation[1:] == ["mcp"], "Default client must launch only the MCP reader.")
    unready = client(cwd, db, invocation)
    require(unready.returncode and not unready.stdout and b"gm init" in unready.stderr,
            "Uninitialized lab must fail quietly with a setup instruction on stderr.")
    gm(db, "init")
    first, other = (gm(db, "demo", scenario)["project"] for scenario in ("trace", "lantern"))
    gm(db, "worker", "--drain")
    before = LAB["fingerprint"](db)
    personal = recall(cwd, db, invocation, other, False)
    require(personal["scope"] == "all" and
            {p["project"] for p in personal["projects"]} == {first, other},
            "Missing or unexpected project.")
    scoped = recall(cwd, db, config(cwd, "--project", first), other, True)
    require(scoped["project"] == first and scoped["evidence"] and scoped in personal["projects"],
            "Bound and personal reads disagree.")
    require(before == LAB["fingerprint"](db), "A client changed the database.")


if __name__ == "__main__":
    os.umask(0o077)
    LAB["verify_server"]()
    with LAB["scratch_database"]() as db, tempfile.TemporaryDirectory() as cwd:
        check(cwd, db)
    print("MCP passed startup, discovery, shared and bound reads, unchanged data and shutdown.")
