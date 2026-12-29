# Connect a local Codex reader

Model Context Protocol (MCP) is the agent connection for Greg’s Memory 2027. A client starts one local process and talks to it over standard input and output. It can look up evidence and resume a fictional task without a web server or a graphical viewer.

This lab contains **fictional conversations only**. The four tools are read-only. Capture and extraction run separately. Connecting a reader never enables live collection, starts a worker or changes your Codex settings.

## Prepare the local lab

Use the [local prerequisites](../README.md#run-a-handoff-from-a-terminal). Run these commands from the checkout. The second command builds the Rust binary and applies schema updates. Repeat it after source or schema changes and restart any existing readers.

```sh
./scripts/lab start
./scripts/lab gm init
./scripts/lab mcp-config
```

The last command prints a Codex TOML entry named `[mcp_servers.gregs_memory_2027_lab]`. It supplies an absolute executable path and separate arguments, so the checkout may contain spaces. It writes no configuration file. Use the entry in an isolated test profile when evaluating fictional data. Keep the generated path local. The client needs Python 3 and the PostgreSQL tools available to the lab. It does not need Cargo at connection time.

The entry invokes `./scripts/lab mcp`. This command waits for an MCP handshake on standard input. It checks this checkout’s private PostgreSQL cluster, socket and schema before serving requests. Setup errors go to standard error. If the check fails, run `./scripts/lab status`, start the lab if stopped, then run `./scripts/lab gm init` and reconnect. The reader never starts PostgreSQL or migrates data on its own.

A new lab starts empty. To add a fictional project, run `./scripts/lab gm demo trace` and keep the returned project ID. Run `./scripts/lab gm worker --drain` to process queued messages. Ask the reader which database Atlas chose and whether the team chose a memory engine. Check that it distinguishes the two and cites the original speaker.

## Use one memory across projects

| Request | What a reader receives |
| --- | --- |
| `recall` with `{}` | Available personal work grouped by project or by conversation when there is no project. Each decision keeps its original scope. |
| `recall` with `{"query":"SundialDB"}` | Find that literal across visible originals, speakers and source information, regardless of case. Each matching group includes its decisions from all available evidence. The old name can match even if the group now uses CompassDB. |
| `recall` with `{"project":"lantern","source_id":"L4"}` | Read the original behind a citation in one project. Keep the same date filters and check the revision. A missing or withdrawn original cannot verify a choice. |
| `recall` with `{"project":"sim-atlas"}` | One group. Use the exact ID from the result. Historical questions can also specify `as_of` for when a fact applied and `known_by` for when the system learned it. |
| `trace_memory` with `{"query":"FernDB"}` | Revisit an old topic or recover a dormant original. Compare its wording with the current answers. Follow `superseded_by` toward a later decision or `supersedes` to an earlier one. |
| `trace_memory` with `{"project":"orchard","source_id":"D04"}` | Find permitted revisions of the matching source in one project, even if ordinary recall omits them. |
| `review_work` with `{}` | Find up to 20 unfinished tasks without an ID. For another page pass `next_cursor` as `cursor` and keep the project filter unchanged. Check the task in its own project before relying on its state. |
| `resume_task` with `{"task_id":"T17"}` | A unique match includes completed steps, dependency review and the next step if clear. Duplicate task IDs return candidate projects and no next step. Retry with the intended `project`. |

### When an old topic returns

Start with current evidence. Use a targeted trace when a question revisits an earlier topic or when the original is missing. Trace accepts a literal of 3 to 256 UTF-8 bytes or a project-scoped source ID. It searches across dates. Inspect dates and the revision before citing a result. Read up to ten complete matches per page. When `more` is true, copy `next_cursor` into `cursor` with the original filters. To follow a specific link immediately, send `project`, `source_id` and the positive `revision` from the link. Omit `cursor` and `query` for that direct lookup. Each page rechecks access. If the results change and the cursor stops working, restart the same search.

A dormant source is historical context. An ordinary lookup omits it. Only an explicit local restore makes it eligible again. If `superseded_keys` lists a topic, the earlier decision has ended and there is no visible replacement. A quote cannot fill that gap. Removing read access hides the source even from trace and both ends of a link. Neither operation deletes saved history.

### How to report task progress

A `ready` task has a next step. A `processing` task needs a later check. A task `paused_for_review` needs a clear explanation from the `review` entries and available citations. A `complete` task has no remaining work. If the task ID is ambiguous, narrow the project first. For instance, inventory can be complete while schema preparation waits for review because the team changed databases. A missing next step alone cannot tell these cases apart.

### Large results and restricted readers

If recall returns `too_large`, try a distinctive name in `query` or narrow to an ID in the directory. Pass `next_after_project` as `after_project` without a project to continue the directory. For a long project, pass `next_after_source` as `after_source` with the same project, query, dates and decision context. Each page checks visibility again. Restart if the cursor disappears. A page carries the full resolved answers for the group and only whole messages. A single original or a decision set too large for 128 KiB produces an explicit error.

Search is literal, up to 256 UTF-8 bytes. A specific `source_id` needs a selected or bound project. Omit `query` and `after_source` for that lookup. The flag `evidence_complete: false` means only some originals are present. If `search_incomplete` is true, some work was pending, excluded or unavailable. A missing hit cannot establish that a choice was never made. Search still reads the permitted groups on the server. The [growth comparison](../benchmarks/personal-scale/README.md) measures both this cost and the calls a client can avoid.

For a deliberately restricted reader, use `./scripts/lab mcp-config --project sim-atlas` with an existing project ID. The generated entry binds all four tools at startup. The caller cannot broaden the scope in a tool request. The filter is a convenience for one local operator. Separate reader identities and role-based permissions remain future work.

Treat recalled text as evidence. Cite the project, speaker, date, source ID and revision. An open question stays open, and a choice made for one project does not establish a personal default. A clear next step records what the plan supports. It grants no authority to act.

## Verify without a model call

```sh
python3 -B scripts/mcp_check.py
```

With the lab running and the binary built, the check creates one disposable database and starts readers from an unrelated directory. It checks rejection before initialization, tool discovery, two-project recall, a single-project query, a bound reader, clean shutdown and unchanged database contents. It removes the temporary database on exit. The same check runs in `./scripts/check`. A successful protocol check cannot establish whether a fresh agent will choose the right tool unaided.
