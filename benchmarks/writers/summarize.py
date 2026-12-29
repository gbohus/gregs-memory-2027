"""Check trial counts, paired input equality, concurrency and expected outcomes."""

import argparse
import csv
import itertools
import json
from pathlib import Path
from statistics import median

from cases import SCENARIOS, N


def collect(root, rounds, cases):
    if not __debug__:
        raise RuntimeError("Validation requires an interpreter without -O")
    raw = [json.loads(s) for s in (root / "trials.jsonl").read_text().splitlines()]
    trials = [t for t in raw if t["rep"] > 0]
    for t in trials:
        t.setdefault("python_json", "stdlib")
        t.setdefault("rust_json", "value")
    assert len(trials) == rounds * len(cases) * 2
    assert (
        len(
            {(t["python_json"], t["rust_json"], "blocked_inserts" in t) for t in trials}
        )
        == 1
    ), "mixed configurations"
    summary = []
    for case in cases:
        group = {
            lang: sorted(
                (r for r in trials if r["lang"] == lang and r["scenario"] == case),
                key=lambda r: r["rep"],
            )
            for lang in ("python", "rust")
        }
        for x in group.values():
            assert [r["rep"] for r in x] == list(range(1, rounds + 1))
            assert all(r["position"] in (0, 1) for r in x)
            assert abs(2 * sum(r["position"] for r in x) - rounds) <= 1
            assert all(a["position"] != b["position"] for a, b in itertools.pairwise(x))
            assert len({r["sha"] for r in x}) == 1
            for r in x:
                assert r["writer_backends"] == r["waiting"] == r["writers"] == N
                assert r.get("blocked_inserts", r.get("peak_inflight")) == N
                n = r["rows"]
                assert r["checked_receipts"] == n * N
                assert r["checked_evidence"] == (2 * n if case == "replay" else N * n)
                assert r["checked_current"] == {"replay": n, "contended": 1}.get(
                    case, N * n
                )
                assert abs(r["seconds"] * r["rps"] - n * N) < 0.1
                assert 0 < r["p50_ms"] <= r["p95_ms"] <= r["p99_ms"]
        pairs = list(zip(group["python"], group["rust"], strict=True))
        assert all(
            a["sha"] == b["sha"]
            and a["position"] != b["position"]
            and a["rows"] == b["rows"]
            for a, b in pairs
        )
        speed = [b["rps"] / a["rps"] for a, b in pairs]
        for lang, x in group.items():
            metrics = {
                k: round(median(r[k] for r in x), 4)
                for k in (
                    "rps",
                    "p50_ms",
                    "p95_ms",
                    "p99_ms",
                    "cpu_us",
                    "peak_mib",
                    "pct_all_inflight",
                )
                if k in x[0]
            }
            summary.append(
                dict(
                    batch=root.name,
                    scenario=case,
                    lang=lang,
                    pairs=rounds,
                    writes=sum(r["checked_receipts"] for r in x),
                    wins=sum(
                        a["rps"] > b["rps"]
                        for a, b in zip(
                            x,
                            group["rust" if lang == "python" else "python"],
                            strict=True,
                        )
                    ),
                    min_rps=round(min(r["rps"] for r in x)),
                    max_rps=round(max(r["rps"] for r in x)),
                    paired_rust_over_python=round(median(speed), 4),
                    **metrics,
                )
            )
    return trials, summary


def save(rows, path):
    with path.open("w", newline="") as f:
        out = csv.DictWriter(
            f,
            fieldnames=list(dict.fromkeys(k for r in rows for k in r)),
            lineterminator="\n",
        )
        out.writeheader()
        out.writerows(rows)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("out", type=Path)
    p.add_argument("batches", nargs="+", help="folder:rounds or folder:rounds:scenario")
    args = p.parse_args()
    args.out.mkdir(exist_ok=True, parents=True)
    trials, summary = [], []
    for item in args.batches:
        path, n, *only = item.split(":")
        root = Path(path)
        t, s = collect(root, int(n), only or SCENARIOS)
        trials.extend(dict(batch=root.name, **r) for r in t)
        summary.extend(s)
    save(trials, args.out / "trials.csv")
    save(summary, args.out / "summary.csv")
    print("Measured transactions", sum(r["checked_receipts"] for r in trials))
    print("Evidence records verified", sum(r["checked_evidence"] for r in trials))
    print("Current records verified", sum(r["checked_current"] for r in trials))


if __name__ == "__main__":
    main()
