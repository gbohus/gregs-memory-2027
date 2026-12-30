"""Check that recovery respects access changes and progress after a backup.

No live profiles or existing databases. Run with python3 -B from the repository root.
"""

from contextlib import contextmanager
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
from time import monotonic, sleep

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from rehearse import LAB, PROJECT, SESSION, TASK, SENT, RECEIVED, record, require

DATABASE, PORT = "gm27_test_recovery", "57339"
EARLY, LATEST = "gm_after_first_withdrawal", "gm_after_both_withdrawals"
BASELINE = ROOT / "tests/fixtures/codex-lab/baseline.jsonl"
SEGMENT = re.compile("[0-9A-F]{24}")
POINT_MISSING = "recovery ended before configured recovery target was reached"


class Drill:
    def __init__(self, root, bin_dir):
        self.root = root
        self.bin_dir = bin_dir
        self.socket = root / "run"
        self.socket.mkdir(mode=0o700)
        self.env = dict(LAB["environment"](DATABASE), LC_ALL="C", PGHOST=str(self.socket),
                        PGPORT=PORT, GM_SOCKET=str(self.socket), GM_PORT=PORT,
                        PATH=f"{bin_dir}:/usr/bin:/bin")
        self.binary = root / "gm"
        shutil.copy(LAB["GM"], self.binary)

    def pg(self, tool, *args, check=True):
        return subprocess.run([self.bin_dir / tool, *args], env=self.env, cwd=self.root,
                              capture_output=True, check=check, timeout=60, text=True)

    def sql(self, sql, db=DATABASE):
        return self.pg("psql", "-XqAtw", "-v", "ON_ERROR_STOP=1", "-d", db, "-c", sql).stdout.strip()

    @contextmanager
    def server(self, name, gap=False):
        data, log = self.root / name, self.root / f"{name}.log"
        settings = ["-k", str(self.socket), "-h", "", "-p", PORT, "-c", "timezone=UTC",
                    "-c", "hot_standby=off", "-c", "shared_buffers=16MB", "-c", "wal_keep_size=64MB",
                    "-c", "max_wal_size=64MB", "-c", "min_wal_size=4MB"]
        ctl = ("pg_ctl", "-D", data, "-w", "-t", "25")
        try:
            start = self.pg(*ctl, "-l", log, "-o", shlex.join(settings), "start", check=False)
            # During recovery pg_ctl can report success while the server
            # still rejects connections. Inspect the outcome independently.
            until = monotonic() + 20
            while True:
                ready = self.pg("pg_isready", "-t", "1", check=False).returncode
                if ready == 0 or not (data / "postmaster.pid").exists() or monotonic() > until:
                    break
                sleep(0.05)
            if gap:
                require(ready == 2 and POINT_MISSING in log.read_text(),
                        "Missing segment gave unexpected result. " + log.read_text()[-1100:])
            else:
                require(start.returncode == 0 and ready == 0,
                        f"Could not start {name}. " + log.read_text()[-850:])
                require(self.sql("SHOW data_directory", "postgres") == str(data)
                        and self.sql("SELECT pg_is_in_recovery()", "postgres") == "f",
                        "Unexpected server or incomplete recovery.")
            yield
        finally:
            if (data / "postmaster.pid").exists():
                self.pg(*ctl, "-m", "fast", "stop")

    def copy_base(self, name, logs=None, target=LATEST):
        copy = self.root / name
        shutil.copytree(self.root / "base", copy)
        if logs:
            (copy / "recovery.signal").touch(exist_ok=False)
            with (copy / "postgresql.auto.conf").open("a") as config:
                config.write(f"\nrestore_command = 'cp {logs}/%f %p'\n"
                             f"recovery_target_name = '{target}'\n"
                             "recovery_target_action = 'promote'\n")

    def fingerprint(self):
        # Writers are stopped for the entire read. Use the synthetic cluster only.
        names = self.sql("""SELECT quote_ident(relname) FROM pg_class
            WHERE relnamespace='gm'::regnamespace AND relkind IN ('r','p','m')
            ORDER BY relname""").splitlines()
        require(names, "Missing gm schema.")
        rows = {n: sha256(self.sql(f'SELECT to_jsonb(t)::text COLLATE "C" '
                                  f'FROM ONLY gm.{n} t ORDER BY 1').encode()).digest() for n in names}
        return self.sql("SELECT system_identifier FROM pg_control_system()"), rows

    def raw(self, *args, payload=b""):
        return subprocess.check_output([self.binary, *args], input=payload, cwd=ROOT,
                                       env=self.env, timeout=15)

    def gm(self, *args, payload=b""):
        return json.loads(self.raw(*args, payload=payload))

    def mcp(self, tool, **options):
        frames = (record(jsonrpc="2.0", id=1, method="initialize", params={
                      "protocolVersion": "2025-11-25", "capabilities": {},
                      "clientInfo": {"name": "recovery-check", "version": "1"}})
                  + record(jsonrpc="2.0", method="notifications/initialized")
                  + record(jsonrpc="2.0", id=2, method="tools/call",
                           params={"name": tool, "arguments": options}))
        _, reply = map(json.loads, self.raw("mcp", payload=frames).splitlines())
        require(reply["id"] == 2 and not reply["result"]["isError"], "Failed MCP read.")
        return json.loads(reply["result"]["content"][0]["text"])

    def sync(self, transcript, at=RECEIVED):
        self.gm("intake", "sync", "--project", PROJECT, "--session", SESSION, "--at", at,
                payload=transcript)
        self.gm("worker", "--drain")

    def original(self, message):
        return self.sql("SELECT source_id FROM gm.locations "
                        f"WHERE location->>'message_id'='{message}' AND revision IS NULL")

    def seed(self):
        self.pg("createdb", "-w", DATABASE)
        self.gm("init")
        self.sync(BASELINE.read_bytes(), "2027-01-04T12:00:00Z")
        self.gm("plan", *TASK, "--depends", "database", "--steps", "inventory,prepare-schema")
        self.hidden = [self.original(m) for m in ("msg_u01", "msg_a01")]
        self.first = self.original("msg_u02")
        require(all([*self.hidden, self.first]) and len(set(self.hidden)) == 2, "Missing originals.")

    def before(self):
        task = self.mcp("resume_task", task_id="T17")
        visible = self.mcp("trace_memory", query="Cedar")["matches"]
        require({s["source_id"] for s in visible} == set(self.hidden)
                and task["current"][0]["value"] == "FernDB" and task["next_step"] == "inventory"
                and not task["completed"], "Control did not expose the earlier state.")

    def change(self):
        require(self.gm("complete", *TASK, "--step", "inventory")["recorded"], "Receipt missing.")
        require(self.gm("revoke", "--project", PROJECT, "--source-id", self.hidden[0])["revoked"],
                "Access unchanged.")
        self.transcript = BASELINE.read_bytes() + record(timestamp=SENT, type="response_item", payload={
            "type": "message", "id": "msg_u03", "role": "user",
            "content": [{"type": "input_text", "text": "We changed the database to JuniperDB."}],
            "internal_chat_message_metadata_passthrough": {
                "turn_id": "turn-3", "content_item_kinds": ["text"]}})
        self.sync(self.transcript)
        self.later = self.original("msg_u03")
        require(self.gm("forget", "--project", PROJECT, "--source-id", self.later)["changed"],
                "Could not park the new decision.")

    def after(self, second_visible=False):
        # Read before any init, worker, replay or operator action can repair the copy.
        views = [self.mcp("recall"), self.mcp("recall", project=PROJECT, known_by="2027-01-05"),
                 self.mcp("review_work"), self.mcp("resume_task", task_id="T17")]
        for selector in [{"query": "Cedar"}, *({"project": PROJECT, "source_id": s}
                                                for s in self.hidden)]:
            views.append(self.mcp("recall", **selector))
            require(not self.mcp("trace_memory", **selector)["matches"], "Revoked source returned.")
        require(not self.mcp("trace_memory", words="Cedar")["matches"]
                and all(s not in json.dumps(views) for s in ["Cedar", *self.hidden]),
                "A reader disclosed the withdrawn turn.")
        other = self.mcp("trace_memory", project="lagoon", source_id="lagoon-choice")
        require(("SeagrassDB" in json.dumps(views)) == second_visible
                and bool(other["matches"]) == second_visible,
                "The second access change does not match the requested point.")
        direct = self.mcp("recall", project="lagoon", source_id="lagoon-choice",
                          known_by="2027-01-08")
        require(all((t in json.dumps(direct)) == second_visible
                    for t in ["SeagrassDB", "lagoon-choice"]),
                "Exact historical recall did not honor current access.")
        require(all(t not in json.dumps(views) for t in [self.later, "JuniperDB"]),
                "Ordinary recall returned a parked message.")
        task = views[3]
        require(task["state"] == "paused_for_review" and task["next_step"] is None
                and task["review"] == {"database": "unavailable"} and not task["current"]
                and task["completed"] == ["inventory"] and task["remaining"] == ["prepare-schema"],
                "The reader lost a receipt or trusted a superseded decision.")
        old, = self.mcp("trace_memory", project=PROJECT, source_id=self.first)["matches"]
        new, = self.mcp("trace_memory", project=PROJECT, source_id=self.later)["matches"]
        link, = old["superseded_by"]
        require("FernDB" in old["text"] and "JuniperDB" in new["text"] and new["dormant"]
                and link["to"]["source_id"] == self.later and new["supersedes"] == [link]
                and not any(a["key"] == "database" for a in old["current"] + new["current"]),
                "Lost a link or revived database approval.")

    def retry(self):
        original = self.fingerprint()
        self.sync(self.transcript)
        require(not self.gm("complete", *TASK, "--step", "inventory")["recorded"],
                "Duplicate receipt.")
        self.after()
        require(self.fingerprint() == original, "Retry changed retained data.")
        previous = int(self.sql("SELECT max(event_id) FROM gm.memory_events"))
        require(self.gm("restore", "--project", PROJECT, "--source-id", self.later)["changed"]
                and int(self.sql("SELECT max(event_id) FROM gm.memory_events")) > previous,
                "New audit event did not advance.")
        task = self.mcp("resume_task", task_id="T17")
        require(task["current"][0]["value"] == "JuniperDB" and task["next_step"] is None
                and task["review"] == {"database": "changed"}, "Restored memory bypassed review.")

    def run(self):
        data, base, full, gap = (self.root / n for n in ("source", "base", "all", "gap"))
        self.pg("initdb", "-D", data, "--username=gm_local", "--locale=C", "--encoding=UTF8",
                "--auth-local=trust", "--auth-host=reject", "--wal-segsize=1")
        full.mkdir()
        gap.mkdir()
        with self.server("source"):
            self.seed()
            self.before()
            version = self.sql("SHOW server_version")
            self.pg("pg_basebackup", "-D", base, "-c", "fast", "-X", "stream", "-w")
            self.pg("pg_verifybackup", base)
            self.sql("SELECT pg_switch_wal()")
            self.change()
            # A later withdrawal makes the first valid point unsafe for current use.
            marker = record(request_id="lagoon-first", message={
                "project": "lagoon", "speaker": "Riley", "role": "lead",
                "source_id": "lagoon-choice", "revision": 1, "said_on": "2027-01-08",
                "learned_on": "2027-01-08", "text": "I chose SeagrassDB as the database."})
            self.gm("capture", payload=marker)
            self.gm("worker", "--drain")
            self.after(second_visible=True)
            early = self.fingerprint()
            first_point = self.sql(f"SELECT pg_walfile_name(pg_create_restore_point('{EARLY}'))")
            self.sql("SELECT pg_switch_wal()")
            require(self.gm("revoke", "--project", "lagoon", "--source-id", "lagoon-choice")["revoked"],
                    "Second withdrawal failed.")
            self.after()
            latest = self.fingerprint()
            wanted = self.sql(f"SELECT pg_walfile_name(pg_create_restore_point('{LATEST}'))")
            end = self.sql("SELECT pg_walfile_name(pg_switch_wal())")
            require(end >= wanted > first_point and latest != early, "Missing later access change.")
            # Only copy closed segments from this one temporary server. We
            # retain enough WAL to finish this small, single-timeline trial.
            first = re.search(r"\(file ([A-F0-9]{24})\)", (base / "backup_label").read_text())[1]
            for item in (data / "pg_wal").iterdir():
                if SEGMENT.fullmatch(item.name) and first <= item.name <= end:
                    shutil.copyfile(item, full / item.name)
                    if item.name != wanted:
                        os.link(full / item.name, gap / item.name)
            require((full / wanted).is_file() and (full / end).is_file()
                    and not (base / "pg_wal" / wanted).exists(), "Missing isolated log segments.")

        self.copy_base("stale")
        with self.server("stale"):
            self.before()
            require(self.fingerprint() not in (early, latest), "Stale control passed the state comparison.")

        self.copy_base("missing", gap)
        with self.server("missing", gap=True):
            pass

        self.copy_base("historical", full, target=EARLY)
        with self.server("historical"):
            recovered = self.fingerprint()
            require(recovered == early and recovered != latest, "Wrong historical point.")
            self.after(second_visible=True)

        start = monotonic()
        self.copy_base("restored", full)
        with self.server("restored"):
            require(self.fingerprint() == latest, "Wrong point or source lineage.")
            self.after()
            verified = monotonic() - start
            self.retry()

        print(json.dumps({
            "postgres": version, "binary_sha256": sha256(self.binary.read_bytes()).hexdigest(),
            "base_bytes": sum(p.stat().st_size for p in base.rglob("*") if p.is_file()),
            "closed_segments": len(list(full.iterdir())),
            "log_bytes": sum(p.stat().st_size for p in full.iterdir()),
            "base_alone": "withdrawn turn visible, inventory pending",
            "missing_segment": "required target unreachable, startup refused",
            "earlier_named_point": "matched historical state, exposed second withdrawn source",
            "target": LATEST, "tables_matched": len(latest[1]), "matches_latest": True,
            "copy_through_read_checks_seconds": round(verified, 3),
            "reader": "both withdrawals honored, change parked, inventory complete, review required",
            "retry": "no duplicate, later restoration preserved plan review",
        }, indent=2))


def main():
    os.umask(0o077)
    bin_dir = ROOT / ".local/pg/bin"
    if not (bin_dir / "pg_ctl").is_file():
        control = shutil.which("pg_ctl")
        require(control, "Install PostgreSQL server utilities and put them on PATH.")
        bin_dir = Path(control).absolute().parent
    root = Path(tempfile.mkdtemp(prefix="gm27-drill-", dir="/tmp")).resolve()
    try:
        # The restore command below is run by a shell in the private copy.
        require(re.fullmatch(r"[/a-zA-Z0-9_-]+", str(root)), "Unexpected temporary path.")
        Drill(root, bin_dir).run()
    finally:
        if any(root.glob("*/postmaster.pid")):
            print(f"Check the temporary cluster before cleanup at {root}", file=sys.stderr)
        else:
            shutil.rmtree(root)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as exc:
        if exc.stderr:
            print(exc.stderr[-1200:], file=sys.stderr)
        raise
