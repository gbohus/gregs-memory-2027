# Twenty conversations arriving together

Can a fresh local reader recover its own decision when 20 conversations signal at once? This benchmark runs the Rust fixture follower, its background worker and a separate CLI reader for every fictional conversation. All inputs come from the benchmark. Live capture stays off.

## December 29, 2026 results

**All 100 conversations returned their own decision and correct source.** The first read succeeded for 52. Another 44 needed two reads and four needed three. Before the transcripts arrived, all 100 readers withheld the answer and all nine tables in each database were free of the fictional choice text.

| Interval in milliseconds | Conversations | Median | p95 | Maximum |
| --- | ---: | ---: | ---: | ---: |
| Signal invocation to receipt | 100 | 221.978 | 434.213 | 520.419 |
| File close to first correct read | 100 | 410.423 | 654.969 | 756.607 |

Keep the signal limited to metadata and let readers indicate when a transcript is pending. The slowest signal took over half a second. Check the effect of a synchronous signal on typing and submission before connecting it to a real client.

[Raw observations](results.json) list the same 20 conversations in matching order across each round's arrays. The medians and nearest-rank p95 values use all 100 timings per interval. The 20 signal calls shared a common overlap of 7.790 to 20.383 ms each round. The first and last files closed 24.308 to 30.831 ms apart. Overlapping process invocations do not imply simultaneous database commits.

The run used one Apple silicon Mac with PostgreSQL 18.7 and Python 3.14.3. The Rust debug binary SHA-256 was `11f181b7a8270c88ed98ba43a3ef21203dc2c3e1a42abbef2d1d8224e4b6a8c1`.

## Reproduce

From the repository root, with the lab running, build the current binary and run the benchmark.

```sh
./scripts/lab status
CARGO_HOME="$PWD/.local/cargo" cargo build --locked --offline --bin gm
python3 benchmarks/follow/measure.py --smoke
python3 benchmarks/follow/measure.py > /tmp/gm27-follow.json
```

The smoke check runs one round. The full run uses five fresh scratch databases and five new follower processes. Standard output contains numeric results. Versions, the binary digest and progress go to standard error. The worker, fixture files and scratch database are removed at the end of each round.

## How a round works

1. Let the follower discover 20 files containing only synthetic session headers. Each has its own projectless reading scope. Every file reuses the same turn and native message IDs to catch mistakes in scoping.
2. Release 20 `gm intake signal` invocations from a barrier. The signal includes a unique fictional database choice. Each CLI must return an empty JSON object. Verify that all 20 invocations overlap and that all 20 readers report missing dialogue. Check committed lab rows for any choice text and require zero stored sources.
3. Release 20 writers from a second barrier. Each appends its complete permitted prompt and closes its file. Each reader starts a fresh `gm recall` process immediately, retrying after 75 ms only while recall reports incomplete history or pending work.
4. Fail on a wrong or premature answer. Require exactly one matching user message, original timestamp, receipt date, native identifiers, decision, summary and citation per conversation. Reject foreign choices anywhere in a response. Verify all 20 rows have finished processing.

The first interval runs from CLI invocation to receipt. The second runs from file close to the first completed correct read. They exclude the integrity checks between them. Both include process startup and local connection overhead. The second also includes directory scans, worker scheduling and reader retries. These are CLI timings for tiny synthetic inputs. They do not establish ordinary chat latency or sustained throughput. The storage check covers committed table rows only.
