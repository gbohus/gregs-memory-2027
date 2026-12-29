"""Fault injection at the benchmark verifier boundary. No running database required."""

import copy
import csv
import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import MagicMock

from cases import HERE, N, generate, verify
from summarize import collect


class Verification(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        fixture = generate(Path(self.tmp.name) / "replay", "replay", 2)
        self.expected = fixture["expected"]
        attempts, evidence, current = copy.deepcopy(self.expected)
        self.receipts = attempts
        self.sessions = [(i, 1000 + i) for i in range(N)]
        self.evidence = [(s, r, k, p) for (s, r), (k, p) in evidence.items()]
        self.current = [(k, s, r) for k, (r, s) in current.items()]

    def check(self):
        # Inject exactly the four result sets returned by the read-only verifier queries.
        db = MagicMock()
        db.execute.side_effect = [
            MagicMock(**{"fetchall.return_value": self.receipts}),
            MagicMock(**{"fetchall.return_value": self.sessions}),
            self.evidence,
            self.current,
        ]
        return verify(db, self.expected)

    def test_good_control(self):
        self.assertEqual(self.current, [(1, 1, 2), (2, 2, 2)])
        self.assertEqual(
            self.check(),
            {
                "checked_receipts": 40,
                "checked_evidence": 4,
                "checked_current": 2,
                "writer_backends": 20,
            },
        )

    def test_dropped_acknowledgment(self):
        self.receipts.pop()
        with self.assertRaisesRegex(RuntimeError, "receipts"):
            self.check()

    def test_stale_correction_same_count(self):
        self.current[0] = (1, 1, 1)
        with self.assertRaisesRegex(RuntimeError, "current"):
            self.check()

    def test_changed_author_same_count(self):
        self.evidence[0][3]["speaker"] = "unrelated source"
        with self.assertRaisesRegex(RuntimeError, "evidence"):
            self.check()

    def test_missing_earlier_version(self):
        self.evidence.pop()
        with self.assertRaisesRegex(RuntimeError, "evidence"):
            self.check()

    def test_reused_database_session(self):
        self.sessions[-1] = (N - 1, 1000)
        with self.assertRaisesRegex(RuntimeError, "connection"):
            self.check()

    def test_duplicate_origin(self):
        self.evidence.append(self.evidence[0])
        with self.assertRaisesRegex(RuntimeError, "evidence"):
            self.check()

    def test_duplicate_current(self):
        self.current.append(self.current[0])
        with self.assertRaisesRegex(RuntimeError, "current"):
            self.check()

    def test_boolean_instead_of_version_number(self):
        item = next(p for _, rev, _, p in self.evidence if rev == 1)
        item["revision"] = True
        with self.assertRaisesRegex(RuntimeError, "evidence"):
            self.check()


class TrialLog(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.folder = Path(self.tmp.name)
        path = HERE / "results" / "trials.csv"
        with path.open(newline="") as fp:
            self.rows = [
                {
                    k: v
                    if k in {"scenario", "lang", "sha", "python_json", "rust_json"}
                    else json.loads(v)
                    for k, v in row.items()
                    if v and k != "batch"
                }
                for row in csv.DictReader(fp)
                if row["batch"] == "agents" and row["scenario"] == "replay"
            ]

    def check(self):
        (self.folder / "trials.jsonl").write_text(
            "".join(json.dumps(row) + "\n" for row in self.rows)
        )
        return collect(self.folder, 6, ["replay"])

    def test_good_control(self):
        trials, summaries = self.check()
        self.assertEqual(len(trials), 12)
        self.assertEqual(len(summaries), 2)

    def test_missing_run(self):
        self.rows.pop()
        with self.assertRaises(AssertionError):
            self.check()

    def test_mixed_configurations(self):
        self.rows[0]["python_json"] = "orjson"
        with self.assertRaisesRegex(AssertionError, "mixed configurations"):
            self.check()

    def test_only_nineteen_writers(self):
        self.rows[0]["blocked_inserts"] = 19
        with self.assertRaises(AssertionError):
            self.check()

    def test_unequal_inputs(self):
        for row in self.rows:
            if row["lang"] == "rust":
                row["sha"] = "a" * 64
        with self.assertRaises(AssertionError):
            self.check()

    def test_inflated_throughput(self):
        self.rows[0]["rps"] *= 2
        with self.assertRaises(AssertionError):
            self.check()

    def test_no_work(self):
        self.rows.clear()
        with self.assertRaises(AssertionError):
            self.check()


if __name__ == "__main__":
    unittest.main()
