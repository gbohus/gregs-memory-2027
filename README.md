# Greg’s Memory 2027

This local Rust and PostgreSQL lab tests whether a new agent can tell what someone decided, cite the original conversation, and pick up unfinished work after the evidence changes.

The [December 29 build map](docs/gregs-memory-2027-build-map-2026-12-29.png) shows the working prototype in solid teal and remaining local work in dashed orange. The active scope is Codex on one Mac. Claude and Gemini integration, cloud hosting and cross-device access are deferred until Greg reopens them.

**Use fictional examples only.** The operator supplies the speaker and role. The lab has no account authentication, secret filtering, live conversation hook or remote service. It runs a small set of English extraction rules. A successful example says nothing about arbitrary dialogue. The [project Pages](https://chatgpt.com/space/page_6b33fd8dae3c8191af96af51c880dac4) hold design decisions and [experiment results](https://chatgpt.com/space/page_a8db14a8e3fc8191abc166b63c8bbef2).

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

## Run other checks

- `./scripts/lab serve` initializes the schema, serves the optional workspace at `http://127.0.0.1:7717/` and runs the worker. Use Ctrl+C to stop it. `./scripts/lab gm worker` runs just the worker. A capture receipt confirms durable storage. Check pending and failed counts before relying on a decision.
- `./scripts/lab gm mcp --project "$project"` starts a read-only MCP server over standard input and output for one lab project. It exposes `recall` and `resume_task`. A task ID identifies a plan inside that project. The dates in the fictional conversation are independent of the computer’s calendar. Point a temporary test client at the launcher with those arguments. No command here installs a client integration.
- `./scripts/lab test` runs the Rust suite including database and process tests in a disposable database. Plain `cargo test` skips the database-dependent tests.
- `./scripts/lab restore-check` compares a fresh dump against a disposable local restore. Pause writers during comparison. `./scripts/lab backup .local/lab.backup` creates a private archive at a new path and refuses to overwrite an existing one.
- `./scripts/lab status` checks the cluster. Stop clients and workers, then run `./scripts/lab stop` to stop the database and retain its data.

Keep local state, transcripts, client logs and backups out of Git. Only the three explicitly named synthetic transcript fixtures are tracked.
