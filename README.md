# Greg’s Memory 2027

This local Rust and PostgreSQL lab tests whether a new agent can tell what someone decided, cite the original conversation, and pick up unfinished work after the evidence changes.

**[Connect through Model Context Protocol (MCP)](docs/mcp.md).** Greg chose MCP as the agent interface. One local connection searches all permitted work by default, including conversations without a project. Each decision keeps its original scope. If two projects use the same task ID, the reader sees both project IDs and no next step until the project is clear. The [four fresh Codex trials](benchmarks/personal/README.md) cover both situations. A local filter can narrow the results. The single-user lab records source identities where available and leaves reader roles for later.

The [runtime diagram](docs/gregs-memory-2027-runtime-2026-12-29.png) follows a fictional choice from the first message to a fresh reader. Solid arrows show what works in the lab. Dashed arrows show future work. The [earlier build map](docs/gregs-memory-2027-build-map-2026-12-29.png) records the first 50 checks, before the interrupted capture exercise. The active scope is Codex on one Mac. Claude and Gemini integration, cloud hosting and cross-device access are deferred until Greg reopens them.

**Use fictional examples only.** No live hook, file watcher, account authentication or remote service is installed. A small English grammar handles the exercises. Simulated intake screens for some sensitive text. It can miss a secret or exclude an ordinary message. The direct lab editor accepts operator-supplied roles and text without that screen. The [project Pages](https://chatgpt.com/space/page_6b33fd8dae3c8191af96af51c880dac4) hold design decisions and [experiment results](https://chatgpt.com/space/page_a8db14a8e3fc8191abc166b63c8bbef2).

If you only remember a name, give the MCP `recall` tool `{"query":"SundialDB"}`. It can locate the original across projects and show a later replacement beside it. Large histories can be read in pages. The [growth comparison](benchmarks/personal-scale/README.md) describes where the earlier reader lost access and what changed.

## Run a handoff from a terminal

Use a Unix checkout and a regular user. The tested Mac had Rust and Cargo 1.93.1, Python 3.14.3 and PostgreSQL 18.7. Install the PostgreSQL server tools together with the client tools on `PATH` or under `.local/pg/bin`. The launcher creates its own private cluster and Unix socket under `.local`. A short checkout path helps with Unix socket length limits. The first build needs access to the locked Cargo dependencies.

Run these commands from the repository root with the other lab workers stopped for a deterministic walkthrough.

```sh
./scripts/lab start
./scripts/lab gm init
project=$(./scripts/lab gm demo trace | python3 -c 'import json,sys; print(json.load(sys.stdin)["project"])')
./scripts/lab gm worker --drain
./scripts/lab gm recall --project "$project"
```

In the Atlas scenario, look for a confirmed database, an open engine choice and the original speaker. A Slack quotation refers to the same Codex source. Try `--known-by 2027-01-02` to limit the evidence available to the reader. In `correction` and `change`, compare `--as-of 2027-01-05` (what applied then, given current evidence) to `--known-by 2027-01-05` (what the service knew then).

```sh
./scripts/lab gm plan --project "$project" --task T17 --depends database --steps inventory,prepare
./scripts/lab gm complete --project "$project" --task T17 --step inventory
./scripts/lab gm resume --project "$project" --task T17
```

The next step is `prepare`. Repeating `complete` for `inventory` returns `recorded: false`. Completion records a lab receipt. It performs no external work. To simulate loss of access **only in this new scenario**, run the following commands. Withdrawal permanently hides the source in this lab, including in historical results. It leaves the stored rows intact.

```sh
./scripts/lab gm revoke --project "$project" --source-id msg_u02
./scripts/lab gm resume --project "$project" --task T17
```

The completed step remains recorded. The database is now unavailable, so the next step is withheld.

## Rehearse an interruption and restore

With the lab running, use `python3 -B scripts/rehearse.py`. It creates two disposable databases and starts a new scripted read-only MCP client at each checkpoint. It makes no model calls. A separate trial used three fresh Codex CLI sessions to check what a reader would say.

| Checkpoint | What a reader should see |
| --- | --- |
| Riley chooses FernDB and finishes inventory | Prepare the schema next. |
| An interrupt arrives, then half a message | Leave the database unsettled and hold the next step. |
| Restore into a second database | Inventory is complete and the transcript is still incomplete. |
| The full transcript arrives twice | One new source waits for processing. |
| A worker drains the queue | Riley switched to JuniperDB. Recheck the plan before preparing the schema. The separate forgotten turn stays gone. |

## Inspect simulated capture

Greg approved retaining screened user prompts and final assistant replies. Credentials, instructions from the application, private reasoning, tool logs, attachments and anything that cannot be screened reliably stay out. Keep live capture off during testing.

The recommended experiment uses `intake signal`. It records the turn and what is missing. Only the complete transcript supplies text. A session cannot switch between signal and direct hook modes. If coverage changes because a user prompt was skipped, earlier dependent plans wait for review. A skipped assistant reply alone cannot change the lead’s decision. The direct hook path remains a fictional comparison.

The `follow-fixtures` command is restricted to a disposable test database and its own private fixture folder. It never takes a path from a hook. It checks for changed files every 150 ms, verifies the old prefix and waits for complete new records. Each conversation without a project retains a separate identity. To reproduce the automatic path use the [20-conversation exercise](benchmarks/follow/README.md) or run the full test suite. The [blind handoff exercise](benchmarks/handoff/README.md) checks reader behavior before and after replay.

To put the small fictional Atlas example in the running lab, use the following commands. Repeating the snapshot reuses the original source IDs.

```sh
./scripts/lab gm intake sync --project sim-atlas --session fiction-101 --at 2027-01-04T12:00:00Z < tests/fixtures/codex-lab/baseline.jsonl
./scripts/lab gm intake status --project sim-atlas --session fiction-101
./scripts/lab gm worker --drain
./scripts/lab gm recall --project sim-atlas
```

- `intake hook` accepts one synthetic UserPromptSubmit, Stop or Interrupt envelope on standard input. It ignores the supplied transcript path. An optional `--hook-output` returns an empty JSON object on success so receipts stay out of the conversation. A normal receipt reports counts after the transaction commits. A worker wakes on a PostgreSQL notification and also checks every three seconds while idle. See [measured timings and limits](benchmarks/capture/README.md).
- `sync` takes the complete synthetic transcript on standard input. It verifies the previously accepted prefix and processes new complete lines. A partial record, missing prompt or disputed delivery holds current conclusions. A matching original can resolve a dispute. A new ID never counts as permission to switch projects. The example uses `/demo/Atlas`. The `--no-project` variant uses `/demo/Personal` and a separate reading scope for each conversation.
- Use a `sim-` project and `fiction-` session for every intake operation. Supply a fictional UTC receipt time with `--at` for hook, sync and resume. `pause` skips new material. `resume` needs a complete snapshot to skip the paused interval. Late hooks without an original timestamp must wait for the transcript. The lab accepts up to 64 KiB per record and 8 MiB per snapshot.
- `forget --source-id ID` removes the simulated turn and its reply from current lab rows. Opaque markers prevent reintroduction on replay. This does not erase original transcripts, past exports, old database pages, logs or backups. If the full transcript reveals an attachment a text-only hook omitted, a provisional copy may have been visible before reconciliation. Real collection remains off.

## Browse PostgreSQL on this Mac

In TablePlus, open **Greg’s Memory 2027 · Read only**, choose the **browse** schema at the lower left and open **sources**. The `body` column holds original text, `claims` shows what the worker extracted and `locations` traces a source to its conversation. Each revision has a row. Summaries are rebuilt on read. The nine views reflect current data and omit withdrawn sources. The profile sees all fictional lab projects. It is a convenience for the local operator and supplies no isolation between users on the same Mac account.

On a new initialized checkout, `./scripts/lab enable-reader` optionally creates the local reader role and views once. Use the socket directory printed by that command as the PostgreSQL host, port `57327`, database `gm27_lab`, user `gm_reader` and no password in this socket-only lab. The server accepts no TCP connections. The optional views and grants stay out of backups so the receiving machine can create its own reader. Leave the cluster files managed by PostgreSQL.

## Run other checks

Use `./scripts/check` after a first build. It runs format, JavaScript, Git whitespace, Clippy, database, process and restore checks offline. It fails if the PostgreSQL tests are skipped.

- `./scripts/lab serve` initializes the schema, serves the optional workspace at `http://127.0.0.1:7717/` and runs the worker. Use Ctrl+C to stop it. `./scripts/lab gm worker` runs just the worker. A capture receipt confirms durable storage. Check pending and failed counts before relying on a decision.
- After `./scripts/lab gm init`, use `./scripts/lab mcp-config` to print the local Codex entry. It launches the prebuilt read-only server with `./scripts/lab mcp`. Pass `--project "$project"` at startup to limit that connection. The two tools are `recall` and `resume_task`. No command here installs a client integration or enables capture.
- `./scripts/lab gm recall` shows all groups. `./scripts/lab gm resume --task T17` checks for matching tasks across all projects. Add `--project "$project"` to narrow either command. A new task, step receipt or source withdrawal always names the target explicitly.
- `./scripts/lab test` runs the Rust suite including database and process tests in a disposable database. Plain `cargo test` skips the database-dependent tests.
- `./scripts/lab restore-check` compares a fresh dump against a disposable local restore. Pause writers during comparison. `./scripts/lab backup .local/lab.backup` creates a private archive at a new path and refuses to overwrite an existing one.
- `./scripts/lab status` checks the cluster. Stop clients and workers, then run `./scripts/lab stop` to stop the database and retain its data.

Keep local state, transcripts, client logs and backups out of Git. Only the three explicitly named synthetic transcript fixtures are tracked.
