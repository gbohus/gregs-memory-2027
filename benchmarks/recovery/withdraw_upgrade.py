"""Check access withdrawals before, during and after an extractor upgrade.

With the local lab running, pass paths to the old and new gm binaries.
Each trial uses an independent scratch database and fictional messages.
"""

import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
from rehearse import LAB, gm, read, record, require

PROJECT = "lantern"
SCOPE = ("--project", PROJECT)
TASK = (*SCOPE, "--task", "T17")
CHOICE = ("Today, January 3, I chose PostgreSQL as the database for Project Lantern. "
          "We haven’t chosen a memory engine.")


def admit(db, source, day, text):
    message = dict(project=PROJECT, source_id=source, revision=1, speaker="Riley",
                   role="lead", said_on=day, learned_on=day, text=text)
    receipt = gm(db, "capture", payload=record(request_id=source, message=message))
    require(receipt["status"] == "accepted", "Failed to capture the fictional message.")
    gm(db, "worker", "--drain")


def database(answers):
    return [(a["status"], a["value"], [c["source_id"] for c in a["citations"]])
            for a in answers if a["key"] == "database"]


def trial(db, old, new, timing):
    LAB["GM"] = old
    gm(db, "init")
    admit(db, "L3", "2027-01-03", CHOICE)
    gm(db, "plan", *TASK, "--depends", "database", "--steps", "inventory,prepare")
    gm(db, "complete", *TASK, "--step", "inventory")
    admit(db, "L4", "2027-01-04", "We switched the database to PineDB.")
    task, history = read(db, ("resume_task", {"task_id": "T17"}),
                         ("trace_memory", {"query": "PostgreSQL"}), project=PROJECT)
    edge, = history["matches"][0]["superseded_by"]
    require(database(task["current"]) == [("confirmed", "PineDB", ["L4"])]
            and task["review"] == {"database": "changed"} and task["next_step"] is None
            and edge["from"]["source_id"] == "L3" and edge["to"]["source_id"] == "L4",
            "The original reader did not recognize the replacement.")

    def withdraw():
        gm(db, "revoke", *SCOPE, "--source-id", "L4")

    if timing == "before":
        withdraw()
    LAB["GM"] = new
    gm(db, "init")
    if timing == "during":
        pending = gm(db, "recall", *SCOPE)
        require(pending["pending"] == 2 and not pending["answers"],
                "Choose builds that reprocess both original messages on upgrade.")
        withdraw()
    gm(db, "worker", "--drain")
    if timing == "after":
        withdraw()

    current, historical, history, restricted, task, work = read(
        db, ("recall", {}), ("recall", {"known_by": "2027-01-03"}),
        ("trace_memory", {"query": "PostgreSQL"}), ("trace_memory", {"query": "PineDB"}),
        ("resume_task", {"task_id": "T17"}), ("review_work", {}), project=PROJECT)
    returned = json.dumps([current, historical, history, restricted, task, work])
    require("PineDB" not in returned and '"L4"' not in returned
            and not restricted["matches"] and not history["matches"][0]["superseded_by"],
            "The withdrawn choice or its link remained visible.")
    require(database(historical["answers"]) == [("confirmed", "PostgreSQL", ["L3"])]
            and task["completed"] == ["inventory"] and task["remaining"] == ["prepare"],
            "Historical evidence or completed work changed.")
    withheld = (not current["pending"] and not current["failed"]
                and "database" in current.get("superseded_keys", [])
                and "PostgreSQL" not in json.dumps(current["summary"])
                and not database(current["answers"]) and not database(history["matches"][0]["current"]))
    held = (task["review"] == {"database": "unavailable"} and not task["current"]
            and task["next_step"] is None and work["tasks"][0]["next_step"] is None)
    print(f"{timing:<6}  history preserved, withdrawal hidden, "
          f"old choice withheld={withheld}, preparation held={held}")
    return withheld and held


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("old", type=Path)
    parser.add_argument("new", type=Path)
    args = parser.parse_args()
    LAB["verify_server"]()
    passed = True
    with tempfile.TemporaryDirectory(dir=LAB["LOCAL"]) as tmp:
        old = Path(shutil.copy2(args.old, Path(tmp) / "old"))
        new = Path(shutil.copy2(args.new, Path(tmp) / "new"))
        for binary in (old, new):
            print(binary.name, "SHA-256", sha256(binary.read_bytes()).hexdigest())
        for timing in ("before", "during", "after"):
            with LAB["scratch_database"]() as db:
                passed &= trial(db, old, new, timing)
    if not passed:
        raise SystemExit("An old decision or its dependent work regained authority.")


if __name__ == "__main__":
    main()
