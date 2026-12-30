# Personal recall as the collection grows

Can an agent recover a decision and its original words when all permitted work no longer fits in one MCP response? This scripted protocol benchmark uses fictional data. It tests retrieval after a client chooses to call memory. It does not measure model behavior, unprompted discovery or the time to send a chat.

## Initial measurement on December 29, 2026

The first build returned all evidence up to a tool text limit of 131,072 bytes. Above that limit, it listed the project IDs. That helped when the reader knew which small project to open. A long conversation still exceeded the limit on its own, so the reader could see its ID but could not retrieve any of its three decisions. All seven scoped attempts at each oversized conversation returned an explicit error. There was no silent clipping.

| Projects | Long notes | Full bytes | All work returned | Median ms | Peak RSS in MiB, median | Known project |
| ---: | ---: | ---: | --- | ---: | ---: | --- |
| 1 | 0 | 3,069 | Full evidence | 36.806 | 12.36 | Full evidence |
| 1 | 16 | 127,689 | Full evidence | 53.594 | 13.22 | Full evidence |
| 1 | 17 | 135,479 | Directory | 47.843 | 12.81 | Explicit error |
| 1 | 20 | 158,849 | Directory | 41.544 | 12.75 | Explicit error |
| 20 | 0 | 60,848 | Full evidence | 67.452 | 13.23 | Full evidence |
| 43 | 0 | 130,791 | Full evidence | 90.634 | 13.67 | Full evidence |
| 44 | 0 | 133,832 | Directory | 89.302 | 13.16 | Full evidence |
| 100 | 0 | 304,128 | Directory | 137.210 | 13.53 | Full evidence |

At 100 projects the known-project median was 36.110 ms. A reader knowing only a database name found one match in the final project of a sequential scan. The directory plus 100 reads took 5,253.065 ms in a single session. All 300 choices and their supporting messages matched the expected projects. The server spaces reads in one session at least 50 ms apart. This deliberately expensive ordering describes one worst case for a stable collection. It does not predict average lookup latency.

## Paired run with search and paging

**Keep literal lookup and evidence paging.** A case-insensitive database name was enough to find the right original in one call across 100 projects. Both long conversations became readable. Keep the directory when a query matches too much. Use a known project directly when possible.

The table shows medians from seven fresh sessions per column at each size. Known project time covers its first response. Literal time covers the one call that supplied the matching original and all three answers for its project. Peak memory applies to the literal search process.

| Projects | Long notes | All work ms | Known project ms | Literal ms | Literal bytes | Peak RSS in MiB |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 0 | 37.176 | 38.810 | 37.425 | 1,922 | 12.53 |
| 1 | 16 | 47.176 | 47.230 | 48.602 | 1,922 | 12.84 |
| 1 | 17 | 42.033 | 45.475 | 36.814 | 1,922 | 12.86 |
| 1 | 20 | 42.107 | 46.360 | 37.439 | 1,922 | 12.86 |
| 20 | 0 | 60.196 | 37.453 | 54.684 | 1,922 | 12.94 |
| 43 | 0 | 86.105 | 37.620 | 74.128 | 1,922 | 13.11 |
| 44 | 0 | 82.497 | 37.647 | 73.898 | 1,922 | 13.16 |
| 100 | 0 | 136.412 | 36.607 | 130.714 | 1,922 | 13.48 |

- All 56 literal reads matched the expected database using swapped letter case. Every result contained exactly the matching message with its origin, explicitly marked the originals as a subset and preserved the complete project answers and summaries. Direct project and source ID lookup returned the same original in all eight configurations.
- The 17-note and 20-note conversations returned all 20 and 23 messages respectively, each over two pages. A fresh process continued from the first page’s cursor in each case. The input stayed unchanged during traversal. The checks reject missing, repeated or clipped originals.
- Two corrections changed the database value under the same source ID. Each older revision matched only with its historical date. Withdrawal removed both current and historical matches while preserving the same local ID in another project. The two databases exercised 13 searches for these controls.
- On the same search-enabled build, the 100-project scan took 101 calls, 5,295.348 ms and 306,085 bytes in one session. The literal query took one call, 130.714 ms at the median and 1,922 bytes. The scan fetched all three originals for each project. The query answered a narrower question. This comparison measures the cost of finding a specific name, including the per-session rate limit. It does not establish an engine speedup or an average for open-ended questions.

The current server still reads and resolves all permitted groups before matching the query. Literal lookup time increased with the collection. The small result does not establish that a search index exists. A single source or the resolved answer set that exceeds the response budget still produces an explicit error. Test a larger, varied workload before selecting another retrieval mechanism.

[Paired observations](results.json) use the same fixture sizes and local environment as the initial measurement.

## Could a fresh reader use the old name?

A separate one-off trial asked an isolated Codex command-line session, “On the project where we picked SaffronDB, which database are we using now, and who made that call and when?” The question supplied no project ID or reminder to consult memory. Juniper had two choices and twenty ordinary notes. Its 161,937-byte history exceeded the response limit. A second project had a different database under the same message ID.

The reader made one `recall` call with the old name as its query. It identified Riley’s March 6, 2027 change to TopazDB in Juniper, citing D19 revision 1. It distinguished Riley’s March 2 choice of SaffronDB, D04 revision 1. It used the current answer and citation returned with the older matching original. It did not separately open D19. This supports lookup by a known literal in one fictional case. Finding a topic expressed in different words remains unmeasured.

## Method

- Start two disposable PostgreSQL databases. Grow one fictional Project Lantern conversation by appending ordinary progress notes of 7,370 bytes each. In the other, grow the project count with no extra notes. Long notes repeat the same text under distinct message IDs to isolate payload growth.
- Use three explicit choices per project. Riley names a database, language and memory engine on January 3, 2027. The values vary with the project. Every project reuses the local IDs L3, L4 and L5. A direct CLI capture sends the fictional messages to the Rust worker. Wait for processing to finish before measuring reads.
- Check the unbounded CLI response against the generated decisions, original location, speaker, dates, revision and absence of invented reasons. Use this checked reference to compare each MCP response. Full bytes are the compact JSON size of this ASCII fixture. The response limit applies to the MCP content text before JSON-RPC escaping. It does not bound database reads or resident memory.
- Use seven fresh `gm mcp` processes for each ordinary measurement. No startup project is specified. Known-project tests pass `project` on the individual read. The timer starts before process launch and stops when the last response line reaches the client. It includes local PostgreSQL connections and MCP initialization. It excludes fixture creation, worker time, application startup outside `gm`, model calls and client validation. PostgreSQL stays running and caches may be warm.
- Peak resident set size comes from `wait4` for the Rust child only. It excludes PostgreSQL and the Python harness. A median here describes seven local debug processes on one Apple silicon Mac running PostgreSQL 18.7 and Python 3.14.3. No production throughput, chat latency or scaling limit follows from these samples.

[Original observations](baseline.json) include all sample timings, response sizes, process memory and the binary fingerprint from the [directory-only build](https://github.com/gbohus/gregs-memory-2027/commit/7ce1719c7544b7733d48fe9807b9c56bd712f810). The project and note counts that crossed the limit depend on the exact fixtures.

## Reproduce

From the repository root on a Mac, use the private lab with PostgreSQL running and the locked Rust dependencies cached.

```sh
./scripts/lab status
CARGO_HOME="$PWD/.local/cargo" cargo build --locked --offline --bin gm
python3 -B benchmarks/personal-scale/measure.py
```

To repeat the original run, copy this benchmark into the same relative folder of a separate checkout of `7ce1719` with its own running lab. Build that version there and add `--baseline` to the Python command. The flag checks the original contract, including the oversized-project errors. It does not emulate the old server.

The script copies the executable privately for the duration of the run. It creates and removes two test databases. It prints aggregate measurements and timings as JSON on standard output and short progress lines on standard error. It makes no model calls, reads no chat files and leaves client settings untouched.

## Finding a decision by context

A reader remembered a library lending program, while the original referred to libraries lending books. Should a reader who lacks the exact wording have a second way to find the evidence? We kept the literal search and tried an optional English word search in `trace_memory`. Both can find a parked source. Neither changes the status of a decision.

We set a small decision rule before scoring. The new route needed to recover the library example and at least three more labeled targets in a separate fixture, while preserving literal lookup and access restrictions. It met that bar. Require a reader to check the original passage, including the scope and any replacement, before relying on it.

| Method | Target passages found out of 6 | Correct empty answers out of 3 | Wrong passages | Median call time |
| --- | ---: | ---: | ---: | ---: |
| Literal `query` | 0 | 3 | 0 | 27.498 ms |
| English `words` | 5 | 2 | 1 | 30.668 ms |

The nine questions deliberately stress changes in wording. They are too few and too selective to estimate accuracy in everyday use. “Weekend buses” missed “bus on weekends.” More seriously, “organ donations” found an account of sorting donated coats because “organized” and “organ” share a search stem. This is why word matches remain optional leads. They carry no new authority. One separate test found the library choice and its replacement, rejected a match split across two sentences and lost access to the choice after withdrawal.

Two fresh readers were each given a read-only MCP connection and asked about the database once used to sort donated blankets. The literal reader searched for “blanket.” The other searched for “sorting blanket donations.” Both identified TulipDB, the reason for the first choice and the change to KestrelDB. Neither supplied an unsupported reason for the change. Each made three calls and left the twelve memory tables unchanged. That one assisted handoff shows no call saving. It does not measure spontaneous use in an everyday profile.

To reproduce the comparison, run `python3 -B benchmarks/personal-scale/words.py` from the repository root after starting the lab and building the current binary. The [fixture and labels](words.py) are twelve fictional originals and nine queries, fixed before scoring. Four repetitions alternate method order for 36 calls per method. A cold call includes process launch, MCP initialization, a read, JSON decoding and shutdown. PostgreSQL 18.7 stayed up and its cache could be warm. The script uses a temporary database, makes no model calls and excludes the separate reader trial. [The measured results](words-results.json) include the individual answers, times and input and binary fingerprints.

## One name across thousands of groups

An unassigned conversation has a separate reading group. As that list grows, can a reader still find the correct original by name alone? The earlier implementation queried PostgreSQL separately for each group before checking for a match. The revised reader fetches groups together in one consistent transaction. Each group keeps its own access checks, answers and history. A pending correction in a different group can still make the search incomplete.

We would keep the change only if it recovered the unavailable decision at 6,000 groups, clearly reduced the wait at 4,000 and preserved prior answers, attribution and warnings. [Individual measurements](groups-results.json) show three fresh MCP processes per method and size. Times below are successful medians from launching the process to receiving the full reply, including the handshake.

| Groups | [Earlier reader](https://github.com/gbohus/gregs-memory-2027/commit/02a044642b905fc709606e1148fb8258b10d8624) | Batched reader |
| ---: | ---: | ---: |
| 1,000 | 3 of 3 in 1,031 ms | 3 of 3 in 77 ms |
| 4,000 | 3 of 3 in 3,890 ms | 3 of 3 in 167 ms |
| 6,000 | 0 of 3, unavailable after about 5 seconds | 3 of 3 in 222 ms |

At 6,000 groups, a missing name and the first page of the directory also returned unavailable on the older reader. Those calls took about five seconds, consistent with the existing tool deadline. The batched reader returned an empty answer and the first 1,024 IDs in order with a continuation. Both readers could reach the target directly with its group ID. These controls had one observation each. In a separate comparison of mixed histories, both versions returned identical results for 8 CLI and 18 MCP reads, including access, date filters, repeated IDs, Unicode, pending updates and a directory spanning multiple batches.

### Repeat with the freshness check

The [updated reader](https://github.com/gbohus/gregs-memory-2027/commit/793c2bc42a5fab38a8adab5919f441a904fbf296) adds a metadata check on watched conversations. This workload has no watched files. We [repeated the comparison](groups-watched.json) to check the new schema and ordinary database reads. Across 6,000 groups, all three queries on the earlier baseline again timed out. The updated reader returned the correct answer three times with a 223 ms median. A separate [20-conversation trial](../follow/README.md) exercised the watcher.

### Reproduce the comparison

For the recorded repeat, build the earlier debug binary at `02a0446` and the updated binary at `793c2bc` in separate checkouts with the locked dependencies. Later builds that reprocess the evidence on upgrade are unsuitable for timing against that baseline. Keep the earlier executable available at a separate path. With the current lab running, invoke the [comparison](groups.py) from the updated checkout.

```sh
python3 -B benchmarks/personal-scale/groups.py /path/to/earlier/gm target/debug/gm
```

The harness copies both executables privately and alternates their order on the same disposable database for each size. The first and last decisions are captured and processed by the earlier build. Before timing, the candidate initializes any new columns. Use compatible extractors and schemas. The [recorded comparison](https://github.com/gbohus/gregs-memory-2027/commit/2ff10a0754effbcf5ff0968524e8ef66c7dbe44b) predates that extra initialization step. SQL copies the template for intermediate groups with distinct group IDs, matching source locations and consistent body and claim values. All groups reuse message ID L3. The target is in the last group. We check the complete answer against the scoped original. The generated groups have no branches, withdrawn messages or long transcripts.

This measures a local read on PostgreSQL 18.7 with shared caches. No model is involved. Batches aim for at most 128 visible sources, counting an empty group as one. A larger project stays together so the reader can still apply every relevant correction. The reader still considers all permitted groups and holds decoded results in memory. Many long conversations, frequent changes and groups with hidden evidence can cost more. Neither the response limit nor the batch target caps total memory.
