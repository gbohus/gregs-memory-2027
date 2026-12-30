# Connect Codex to local memory

Model Context Protocol (MCP) is the agent connection for Greg’s Memory 2027. A client starts one local process and talks to it over standard input and output. It can look up evidence, check unfinished work and, with writes enabled, save a final assistant reply without a web server or a graphical viewer.

Use **fictional conversations only**. Every connection has four read tools. The default connection is read-only and rejects direct calls to `write_memory`. Connecting in either mode leaves live capture off, starts no worker and changes no Codex settings.

## Prepare the local lab

Use the [local prerequisites](../README.md#run-a-handoff-from-a-terminal). Run these commands from the checkout. The second command builds the Rust binary and applies schema updates. Repeat it after source or schema changes and restart any existing clients.

```sh
./scripts/lab start
./scripts/lab gm init
./scripts/lab mcp-config
```

The last command prints a Codex TOML entry named `[mcp_servers.gregs_memory_2027_lab]`. It supplies an absolute executable path and separate arguments, so the checkout may contain spaces. It writes no configuration file. Use the entry in an isolated test profile when evaluating fictional data. Keep the generated path local. The client needs Python 3 and the PostgreSQL tools available to the lab. It does not need Cargo at connection time.

The entry invokes `./scripts/lab mcp`. This command waits for an MCP handshake on standard input. It checks this checkout’s private PostgreSQL cluster, socket and schema before serving requests. Setup errors go to standard error. If the check fails, run `./scripts/lab status`, start the lab if stopped, then run `./scripts/lab gm init` and reconnect. The MCP server never starts PostgreSQL or migrates data on its own.

A new lab starts empty. To add a fictional project, run `./scripts/lab gm demo trace` and keep the returned project ID. Run `./scripts/lab gm worker --drain` to process queued messages. Ask the reader which database Atlas chose and whether the team chose a memory engine. Check that it distinguishes the two and cites the original speaker.

## Save a fictional final reply

Run `./scripts/lab mcp-config --allow-write` to print a replacement entry under the same server name. It launches `./scripts/lab mcp --allow-write`, which adds `write_memory` to the four read tools. To limit reads and writes to one project, use `./scripts/lab mcp-config --allow-write --project lantern-writer`. Reconnect for startup options to take effect.

Projects beginning with `sim-` receive their messages through transcript intake. For these projects, use a read-only connection such as `./scripts/lab mcp-config --project sim-atlas`. Both configuration and startup reject `--allow-write` when bound to one of these projects.

On a connection without a fixed project, call `write_memory` with all five arguments. On a connection bound to `lantern-writer`, omit `project` entirely.

```json
{
  "project": "lantern-writer",
  "conversation_id": "fiction-writer",
  "message_id": "reply-1",
  "said_on": "2027-01-04",
  "final_reply": "I chose BirchDB as the database."
}
```

For a conversation without a project, use an unbound writer and set `"project": null` in the example. Keep that field on every delivery, including retries. Omitting it is an error. The receipt includes a stable `project` group ID for that conversation. Use this ID for `recall` or a read-only connection. Never send it as the project on a write. Two conversations with the same message ID stay separate. The original source keeps both `origin.project` and `origin.project_id` null.

Use known IDs of 1 to 96 ASCII letters, digits, dots, hyphens or underscores. Give the original message date in `YYYY-MM-DD` form. This exercise assumes memory learned the reply on that same fictional day. Use transcript intake to rehearse late delivery. Send only the complete final reply, up to 8,000 UTF-8 bytes. Never write as part of a lookup.

The server screens the IDs and reply before storage and rejects the whole message if screening fails. Keep user prompts, credentials, internal instructions, private reasoning, tool logs and attachments out of this tool. Screening can miss sensitive text.

The server fixes the speaker to `Assistant` and the role to `agent`. Even the words “I chose BirchDB” carry only the authority of a suggestion. An agent cannot record a decision on the user’s behalf.

An `accepted` receipt means PostgreSQL stored the original and queued it for processing. Keep its `source_id` and `revision`. If the connection drops, retry with the same project, conversation ID, message ID, date and exact text. A `replayed` receipt identifies the same original. Reusing a message identity with a different date or text raises a conflict. Check the original before proceeding. Give a genuinely new reply its own stable message ID.

Run `./scripts/lab gm worker --drain` to process the queue once or keep `./scripts/lab gm worker` running in another terminal. The worker extracts claims in the background. Check `pending` and `failed` in `recall` before relying on the result. After processing this example, look up the receipt’s source in `lantern-writer` and verify the speaker and the `suggested` status.

For a previously watched conversation, a changed or unverifiable file can set `awaiting_transcript` before there is any queued work. Treat that group’s originals as history while the flag is set, even when `pending` is zero. Check again before using the affected decision. Continue independent work and mention the wait only when it matters to the request.

### What the local trials established

On December 29, 2026, an isolated Codex client received a fictional reply with a project, stable IDs and a date. It called `write_memory` once and `recall` twice. PostgreSQL contained one original and one receipt. Both reads attributed the suggested LilacDB choice to the assistant. In a separate run a fresh reader was asked which database Westhaven had settled on and who made that call. It found the assistant’s UmberDB recommendation and reported that human approval was missing. These trials used temporary connections. Everyday desktop discovery and automatic saving remain unverified.

Twenty initialized MCP clients tried to store the same fictional message together. Half were bound to its project and half named the project on each call. One insert and 19 retries produced one original. With a second ID, two groups of ten supplied different text. One insert and nine identical retries succeeded. The ten mismatches were rejected. Replaying the first ID after forgetting and after withdrawal left it out of ordinary recall. Both originals remained stored in the disposable database.

## Use one memory across projects

If you know only a display name, call `recall` with `{"query":"Atlas"}` and omit `project`. A message in another project can mention Atlas. The same name may also identify multiple projects. Check the original's `origin.project`, `origin.project_id` and `origin.conversation_id` before choosing a group. For a narrower read, copy the matching snapshot's top-level `project` field exactly. In the fictional example below that ID is `sim-atlas`. Supplying the display name `Atlas` or even the native ID `atlas-west` as a project filter can return an empty result. For a known native ID, search with `{"query":"atlas-west"}`, check the exact native ID on the original, then copy `sim-atlas-west` from the matching group. If all you have is a shared name and two projects fit, ask which project matters before applying either decision.

For a conversation without a project, the snapshot still has a group ID. Both `origin.project` and `origin.project_id` are null. Use the group ID to revisit that conversation and keep the decision within its stated scope.

| Request | What a reader receives |
| --- | --- |
| `recall` with `{}` | Available personal work grouped by project or by conversation when there is no project. Each decision keeps its original scope. |
| `recall` with `{"query":"SundialDB"}` | Find that literal across visible originals, speakers and source information, regardless of case. Each matching group includes its decisions from all available evidence. The old name can match even if the group now uses CompassDB. |
| `recall` with `{"project":"lantern","source_id":"L4"}` | Read the original behind a citation in one project. Keep the same date filters and check the revision. A missing or withdrawn original cannot verify a choice. |
| `recall` with `{"project":"sim-atlas"}` | One group. Use the exact ID from the result. Historical questions can also specify `as_of` for when a fact applied and `known_by` for when the system learned it. |
| `trace_memory` with `{"query":"FernDB"}` | Revisit an old topic or recover a dormant original. Compare its wording with the current answers. Follow `superseded_by` toward a later decision or `supersedes` to an earlier one. |
| `trace_memory` with `{"words":"library lend"}` | Find original sentences about lending at libraries when only the context is familiar. Confirm the subject, reason and current decision in the evidence. |
| `trace_memory` with `{"project":"orchard","source_id":"D04"}` | Find permitted revisions of the matching source in one project, even if ordinary recall omits them. |
| `review_work` with `{}` | Find up to 20 unfinished tasks without an ID. Superseded tasks are omitted. For another page pass `next_cursor` as `cursor` and keep the project filter unchanged. Check the task in its own project before relying on its state. |
| `resume_task` with `{"task_id":"T17"}` | A unique match includes completed steps, dependency review and the next step if clear. Duplicate task IDs return candidate projects and no next step. Retry with the intended `project`. |

### When an old topic returns

Start with current evidence. Use a targeted trace when a question revisits an earlier topic or when the original is missing. Use exactly one of `query` for a literal of 3 to 256 UTF-8 bytes, `words` for English word forms, or `source_id` for a project-scoped citation. It searches across dates. Inspect dates and the revision before citing a result. Read up to ten complete matches per page. When `more` is true, copy `next_cursor` into `cursor` with the original filters. To follow a specific link immediately, send `project`, `source_id` and the positive `revision` from the link. Omit `cursor`, `query` and `words` for that direct lookup. Each page rechecks access. If the results change and the cursor stops working, restart the same search.

When a name is missing, try two or three distinctive words. The `words` field accepts 3 to 256 English letters and spaces. PostgreSQL checks for all the terms in one sentence of the original, in any order. It can find “libraries were lending” from “library lend.” It can also confuse “organ” with “organized.” Read the complete message before using a match. This search cannot reliably find synonyms. Use literal `query` for names, codes and punctuation such as C++. A word search never changes visibility or restores an earlier choice.

A dormant source is historical context. An ordinary lookup omits it. An ordinary forgotten source needs an explicit restore to be eligible again. A turn marked `reverted` stays history only after a conversation edit. If `superseded_keys` lists a topic, the earlier decision has ended and there is no visible replacement. A quote cannot fill that gap. Removing read access hides the source even from trace and both ends of a link. Neither operation deletes saved history.

### How to report task progress

For a changed or disputed choice, `resume_task` may return `planned_sources` keyed by the dependency. Each reference records the exact `source_id` and `revision` used when planning. Use those fields in `trace_memory` with the same project to check what the plan relied on. Compare that evidence with `current`. A missing reference cannot establish an earlier value. The service withholds the entire group of references for a dependency when any source in it is no longer visible in ordinary recall. The optional history is also omitted if it would exceed the response limit.

Another plain confirmation of the same technology from the same verified lead can leave a plan ready while all original sources remain active. Repeating the plan then keeps the existing receipts. A genuine change still calls for a review of the plan. A clear user decision needs no second confirmation.

A `ready` task has a next step. A `processing` task needs a later check. A task `paused_for_review` needs a clear explanation from the `review` entries and available citations. A `complete` task has no remaining work. If the task ID is ambiguous, narrow the project first. For instance, inventory can be complete while schema preparation waits for review because the team changed databases. A missing next step alone cannot tell these cases apart.

Before acting on a decision, use `recall` to check relevant newer originals for a correction the limited parser may have missed. If a search showed only a subset, read the matching group without the search term. Compare scope, speaker, authority and dates. Continue independent work while holding the step that depends on a disputed choice. If the evidence cannot settle it, use the targeted `decision_question` from `resume_task` when present. Apply a clear user decision within its scope without asking again. Never submit the answer as an assistant decision through `write_memory`.

### Follow a replacement plan

From the checkout root, with the [local prerequisites](../README.md#run-a-handoff-from-a-terminal) installed, run the complete fictional handoff. The script builds the local binary and creates its own `sim-atlas` example in two disposable databases. You can skip the earlier Atlas demo and MCP configuration.

```sh
./scripts/lab start
python3 -B scripts/rehearse.py
```

1. **Review the change.** T17 finishes `inventory`. An interruption pauses `prepare-schema`. After restore and replay, Riley’s switch from FernDB to JuniperDB keeps that step on hold. The scripted operator checks the exact original and replacement messages, then uses `gm plan --supersedes T17` to create T18 in the same project with the same dependencies and only the remaining steps, in order.
2. **Follow the handoff.** A fresh read-only MCP client starts without a project filter. On T17, `resume_task` returns `state: "superseded"`, `superseded_by: "T18"` and a null `next_step`. The inventory receipt stays on T17. Only T18 appears in `review_work`. The reader follows the link using `resume_task` with `{"project":"sim-atlas","task_id":"T18"}` and checks that T18 offers `prepare-schema` using JuniperDB.
3. **Check the retry.** The operator submits the same completion twice. Look for `T18   complete`, one local receipt, no unfinished work and confirmation that both temporary databases were removed. This exercise makes no model calls and performs no external work. MCP readers can inspect plans and receipts. Only the lab operator changes them.

In `resume_task`, `superseded_by` and `supersedes` are exact task ID strings. The latter points back from `T18` to `T17`. To understand the decision behind the change, follow a `planned_sources` reference with `trace_memory`. Its `superseded_by` and `supersedes` links connect claims by source ID and revision.

### Large results and restricted readers

If recall returns `too_large`, try a distinctive name in `query` or narrow to an ID in the directory. Pass `next_after_project` as `after_project` without a project to continue the directory. For a long project, pass `next_after_source` as `after_source` with the same project, query, dates and decision context. Each page checks visibility again. Restart if the cursor disappears. A page carries the full resolved answers for the group and only whole messages. A single original or a decision set too large for 128 KiB produces an explicit error.

Ordinary `recall` search is literal, up to 256 UTF-8 bytes. A specific `source_id` needs a selected or bound project. Omit `query` and `after_source` for that lookup. The flag `evidence_complete: false` means only some originals are present. If `search_incomplete` is true, some work was pending, excluded or unavailable. A missing hit cannot establish that a choice was never made. Search still reads the permitted groups on the server. The [growth comparison](../benchmarks/personal-scale/README.md) measures both this cost and the calls a client can avoid.

For a deliberately restricted reader, use `./scripts/lab mcp-config --project sim-atlas` with an existing project ID. The generated entry binds every enabled tool at startup. The caller cannot broaden the scope in a tool request. The filter is a convenience for one local operator. Separate reader identities and role-based permissions remain future work.

Treat recalled text as evidence. Cite the project, speaker, date, source ID and revision. An open question stays open, and a choice made for one project does not establish a personal default. A clear next step records what the plan supports. It grants no authority to act.

## Verify without a model call

```sh
python3 -B scripts/mcp_check.py
```

With the lab running and the binary built, the check creates one disposable database and starts clients from an unrelated directory. It checks rejection before initialization, tool discovery and project scope in both modes, denied writes on read-only connections, two-project recall, a single-project query, clean shutdown and unchanged database contents. It removes the temporary database on exit. The same check runs in `./scripts/check`. A successful protocol check cannot establish whether a fresh agent will choose the right tool unaided.
