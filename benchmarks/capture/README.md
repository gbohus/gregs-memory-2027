# How soon can another reader use a saved decision?

This local experiment checks whether waking the Rust worker at commit speeds up recall while keeping the capture command responsive. Both builds use the same PostgreSQL listener, durable queue and three-second fallback check. The polling control omits only `tx.batch_execute("NOTIFY gm_pending").await?;` in a temporary copy of `src/store.rs`.

## December 29, 2026 results

**Keep the notification and fallback check.** A fresh reader got the complete answer on its first attempt for all 24 measured notification turns. Polling took 21 to 26 reads per turn. All 228 fictional turns across the four rounds passed the evidence checks, including 176 queued with the worker stopped. The notification adds a database command per new source. Revisit this choice if a realistic workload shows a material increase in capture time or a processing failure.

| Interval in milliseconds | Samples per build | Polling median | Polling p95 | Notify median | Notify p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Receipt to correct read | 24 | 2956.618 | 3064.008 | 36.697 | 39.386 |
| Hook receipt, worker running | 24 | 54.072 | 62.744 | 50.563 | 52.169 |
| Hook receipt, worker stopped | 40 | 50.108 | 52.768 | 50.739 | 52.979 |
| Direct receipt, worker stopped | 40 | 34.540 | 36.608 | 34.728 | 37.289 |

[Raw observations and summaries](results.json) were collected on one Apple silicon Mac with PostgreSQL 18.7, Rust 1.93.1 and Python 3.14.3. The build input SHA-256 was `790bf20a413ca09ec8c085b650894324a434295d6cf1f09440b589415457a790`.

## Reproduce

Run from the repository root with the local lab running, the Rust toolchain on your path and the locked dependencies already cached by a lab build.

```sh
./scripts/lab status
python3 benchmarks/capture/measure.py --smoke
python3 benchmarks/capture/measure.py > /tmp/gm27-wakeup.json
```

The runner copies only build inputs and cached crates.io dependencies to a temporary directory. It builds both debug binaries offline, allocates a new disposable database through `scripts/lab` for each round and removes it after the worker exits. It reads no Codex conversations. Standard output contains numeric results. The input digest, versions and progress go to standard error. The short smoke run checks wiring only.

## What the numbers mean

The full run alternates the build order across two pairs of rounds, polling first and last. Each round repeats the fictional prompt “I chose FernDB as the database.” with distinct turn IDs.

1. With the worker stopped, alternate direct and simulated hook writes for two warm-up pairs and 20 measured pairs. Check all 44 receipts are pending, drain the queue and check both projects.
2. Start a fresh worker with one untimed prompt. After each ready read, send the next prompt immediately. Measure 12 serial hook writes and the first correct read after each. A fresh reader retries after 75 ms if the decision is pending.
3. Require the expected speaker, text, unique turns, citations, revision and decision. Reject missing turns, duplicates, errors or an unqualified pending answer.

Receipt time includes CLI startup, connection, durable write and exit. Visibility starts at the writer's exit and ends at the first completed read that returns all expected evidence. That interval includes reader startup and retries. The immediate next write tends to catch the worker near the start of its timeout. This emphasizes idle wake-up delay. Chat latency and concurrent throughput remain unmeasured.

Each median pools the observations for one build. The nearest-rank 95th percentile is the 23rd of 24 sorted live observations, or the 38th of 40 stopped-worker observations. Treat these as small local samples.
