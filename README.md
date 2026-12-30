# Greg’s Memory 2027

This local Rust and PostgreSQL lab tests whether a new agent can tell what someone decided, cite the original conversation, and pick up unfinished work after the evidence changes.

**[Connect through Model Context Protocol (MCP)](docs/mcp.md).** Greg chose MCP for reading and writing memory. The default connection is read-only. Enable `write_memory` at startup to save screened final assistant replies in the fictional lab. Live capture stays off.

One local connection searches all permitted work by default, including conversations without a project. Each decision keeps its original scope. If two projects use the same task ID, the reader sees both project IDs and no next step until the project is clear. The [four fresh Codex trials](benchmarks/personal/README.md) cover both situations. A local filter can narrow the results. The single-user lab records source identities where available and leaves reader roles for later.

Two people named Robin can share a workspace. For native sources, a personal correction has to match the original app, account, author, workspace and project. A lead assigning work to “Robin” establishes the name. Confirming a participant’s completion also needs an unambiguous promise from that author. An unsupported completion stays a report. Only the built-in fictional dialogue uses a speaker name as its identity.

The [runtime diagram](docs/gregs-memory-2027-runtime-2026-12-29.png) follows a fictional choice from the first message to a fresh reader. Solid arrows show what works in the lab. Dashed arrows show future work. The [earlier build map](docs/gregs-memory-2027-build-map-2026-12-29.png) records the first 50 checks, before the interrupted capture exercise. The active scope is Codex on one Mac. Claude and Gemini integration, cloud hosting and cross-device access are deferred until Greg reopens them.

**Use fictional examples only.** No live hook, file watcher, account authentication or remote service is installed. A small English grammar handles the exercises. Simulated intake and MCP writes screen for some sensitive text. For example, a bold password label or a quoted environment key followed by an assigned secret excludes the whole message. Discussing a password reset is still allowed. It can miss a secret or exclude an ordinary message. The direct lab editor accepts operator-supplied roles and text without that screen. The [project Pages](https://chatgpt.com/space/page_6b33fd8dae3c8191af96af51c880dac4) hold design decisions and [experiment results](https://chatgpt.com/space/page_a8db14a8e3fc8191abc166b63c8bbef2).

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

The next step is `prepare`. Repeating `complete` for `inventory` returns `recorded: false`. Completion records a local receipt. It performs no external work. Try finding the remaining step without supplying a task ID.

```sh
./scripts/lab gm review-work --project "$project"
```

If two accounts disagree, check their sources and continue independent work. Hold the step that relies on the disputed choice. If the evidence cannot resolve it, use the targeted `decision_question` from `resume_task` when available. A clear answer settles the choice once.

When a decision changes, `resume_task` can show exactly which earlier source and revision the plan used in `planned_sources`. Use `trace_memory` on that reference to check the original wording. If any original behind the choice is unavailable in ordinary recall, the service leaves out that set of references. A plain repeat of the same technology choice from the same identified lead can leave work ready. Switching databases still holds the affected plan for review and preserves completed steps.

A reviewed replacement can name the plan it supersedes. The operator uses a new task ID in the same project, keeps the dependencies and lists only the remaining steps in order. The old task points forward, retains its receipts and leaves the active work list. A new task without that link stays independent. See [Follow a replacement plan](docs/mcp.md#follow-a-replacement-plan) for an example.

## Forget, revisit and restore

**Never delete an accepted memory.** Forget removes the source from ordinary recall and from the decisions that can authorize a next step. For a simulated conversation all prompts in one turn and its final reply move together. In the optional viewer, choose **Search history** to revisit a topic, then **Inspect to restore** to work in the correct project.

```sh
./scripts/lab gm forget --project "$project" --source-id msg_u02
./scripts/lab gm resume --project "$project" --task T17
./scripts/lab gm trace --query FernDB --project "$project"
./scripts/lab gm restore --project "$project" --source-id msg_u02
./scripts/lab gm resume --project "$project" --task T17
```

If only the context comes to mind, try `./scripts/lab gm trace --words "library lend"`. This finds related English word forms in the same original sentence. Use `--query` for literal names. Read the whole message and check what is current before acting. The [comparison](benchmarks/personal-scale/README.md#finding-a-decision-by-context) includes a wrong match and a miss.

Search history returns whole messages in pages. To continue, repeat the same `trace` command with `--cursor` and its `next_cursor` value. To inspect a specific version directly, use `./scripts/lab gm trace --project "$project" --source-id msg_u02 --revision 1`.

The first resume should report `paused_for_review`. The trace retrieves the original without restoring it. The final resume can offer `prepare` again if the same decision still governs. A new decision can supersede the restored one. History links run from the earlier claim to the replacement, with the topic, reason, effective date and both source revisions. A clear correction repairs a mistaken account. A change applies from its effective date. Neither permits a new step merely because somebody read the history.

If the replacement itself is forgotten, the earlier choice stays superseded. A fresh independent choice can settle the topic. PostgreSQL retains source revisions, extracted claim versions, retired links and visibility events. The service rejects deletion and truncation on saved memory tables. A database administrator can still change the schema. Backups contain retained records, including dormant and restricted material. Keep them private. A restore from an old copy cannot know about later access changes. The [isolated recovery drill](benchmarks/recovery/README.md) showed why a verified backup can still expose a withdrawn answer. Replaying through the latest known change recovered both restrictions and completed work. No continuous archiving is enabled.

To simulate **permanent loss of read access** only in this fictional project, use `revoke`. All revisions then stay out of recall, history and citations even after a restore request. The stored records remain.

```sh
./scripts/lab gm revoke --project "$project" --source-id msg_u02
./scripts/lab gm resume --project "$project" --task T17
```

The completed step remains recorded. The database choice is unavailable, so the remaining step is held.

## Rehearse an interruption and restore

With the lab running, use `python3 -B scripts/rehearse.py`. It creates two disposable databases and starts a new scripted read-only MCP client at each checkpoint. It makes no model calls. A separate trial used three fresh Codex CLI sessions to check what a reader would say.

| Checkpoint | What a reader should see |
| --- | --- |
| Riley chooses FernDB and finishes inventory | Prepare the schema next. |
| An interrupt arrives, then half a message | Leave the database unsettled and hold the next step. |
| Restore into a second database | Inventory is complete and the transcript is still incomplete. |
| The full transcript arrives twice | One new source waits for processing. |
| A worker drains the queue | Riley switched to JuniperDB. Recheck the plan before preparing the schema. The forgotten turn stays out of ordinary answers. |
| The operator reviews the change and replaces T17 | The reader follows T17 to T18. Only schema preparation remains. Retrying completion leaves one local receipt. |

See the [replacement walkthrough](docs/mcp.md#follow-a-replacement-plan) for what the operator and MCP reader each do.

## Recover changes from native Codex conversations

On the lab Mac, start PostgreSQL and build the current binary with `./scripts/lab gm init`. Then run `python3 -B scripts/rehearse_codex.py`. The rehearsal uses the Codex CLI bundled with the macOS app. Each exercise gets a fresh private Codex profile and a disposable database. A local loopback service supplies fixed fictional assistant replies. Codex itself records the dialogue. The exercise leaves ordinary profiles and conversations alone.

The Rust follower reads the first conversation, then stops. Codex resumes the same conversation and records an explicit database change while the follower is offline. After restart a fresh MCP reader must find AspenDB, retain the earlier WillowDB evidence and follow its replacement link. The user decision and assistant suggestion stay distinct. All four source messages keep their original session, turn, message, timestamp and native revision.

In the second exercise the Codex app server accepts a follow-up while the first request is still running. Both user messages share one turn. Distinct message IDs keep the original GraniteDB decision, the switch to NorthDB and the final reply separate. Forgetting via the follow-up covers all three messages. Restarting leaves them dormant. Restoring via the reply brings back NorthDB and the replacement link.

The third exercise interrupts a reply after a user chose WillowDB. Codex writes a cancellation notice in the user role. Its origin identifies it as a system notice. The reader preserves the decision and its exact citation, marks only the answer interrupted and stores the next prompt and reply. User text alone cannot mark an interruption.

The fourth exercise replays a native follow-up with a fictional password while the first prompt is dormant. Restore brings back the original evidence. The sensitive prompt and dependent reply stay out of storage. The earlier choice cannot serve as a current answer from this incomplete turn. Each temporary profile and database is removed on exit.

The first implementation treated a same-day switch as a conflict. For database, language and engine choices, an explicit change or final decision can supersede earlier choices when the same lead’s original timestamps establish the order within a conversation or its inherited history. A later explicit reopening such as “We haven’t chosen a database” can leave the database undecided without disturbing the independent language choice. Missing times, ties or conflicting speakers cannot settle it by arrival order. Reading an earlier choice after the replacement becomes inaccessible cannot make it current again.

The limited English reader recognizes some informal choices. “Yep, we're going with Go. The database is still undecided.” establishes a language for this project and leaves the database open. “Use Go. Hold off.” stays in the evidence without establishing a choice or cancelling an earlier one. A qualifying sentence with no clear subject can make the whole message inconclusive. A fresh agent should inspect the original before inferring why.

A lead’s standalone “Actually, use MySQL instead” can supersede PostgreSQL. When a switch names both technologies, the earlier name matters. “We switched from SQLite to MySQL” conflicts with a record that still says PostgreSQL. A reader holds the dependent plan and asks about the mismatch. If an earlier “Use SQLite instead” later arrives, the two changes fit together. The reader can follow PostgreSQL to SQLite and then MySQL, without asking again. The plan still needs review because its original choice changed. This only handles a narrow set of complete English statements and known technologies.

A lead who says “From now on, make Rust the default language for new services” resolves earlier service defaults. The agent can recheck affected plans without asking which language was chosen. A separate project choice stays in place. The same sentence from an assistant cannot change the rule. When time or authority cannot separate conflicting instructions, the choice stays open.

The fifth exercise starts a conversation and branches twice. Each new chat keeps just its own messages. Three decisions change from ElmDB to MapleDB to BayDB. Forgetting BayDB keeps the four earlier messages available without reviving an old choice. The service checks the point where the branch split, including earlier turns of an ancestor. Two branches can independently replace one decision. If the choices differ, both remain in dispute. Their relative timestamps cannot resolve it. Branch positions stay in PostgreSQL and are omitted from public origins.

The sixth exercise edits the original turn while the watcher is offline. Codex keeps both versions of the conversation on disk. The watcher compares the active filename in the disposable profile's SQLite index with files already checked inside that profile. A missing version or index leaves the answer pending. The reader follows the inherited bytes and record positions, keeps ThornDB and its reply as history, and links the original choice to RoseDB. An edited-out turn cannot be restored as an instruction. An intake status check and a request to forget an edited conversation address the same original conversation ID. Forgetting RoseDB keeps ThornDB historical. Restoring RoseDB recovers its original citation. The added cost is an index check and verification of inherited prefixes after changes. This adapter is specific to the tested local Codex format.

The seventh exercise creates four independent Codex sessions in one temporary profile. Two projects called Atlas choose different databases, SpruceDB and LaurelDB. Lantern chooses CedarDB and an unassigned conversation chooses PlumDB. A name search must find both Atlas projects. Their stable IDs must lead to separate decisions. The reader checks all eight originals after restart without revealing a local directory. The two personal messages have no project.

The rehearsal assigns four known fictional locations in advance. Even before any of them has a saved message, a synthetic input cannot claim someone else’s group. For example, a synthetic Atlas message used to occupy Lantern if it arrived first. A fresh reader then reported the Atlas database as Lantern’s choice. The rehearsal checks that the same input is refused and the correct Lantern decision survives a restart. Project IDs and display names are independent. Unknown locations are rejected. This proves that verified origins survive processing and replay. Everyday desktop project identification, unrestricted language and real-world screening remain unverified.

The eighth exercise branches from a PostgreSQL decision. The next message describes a switch from SQLite to MySQL, leaving the starting point disputed. A final explicit choice of SQLite in the same branch settles the question. Both earlier accounts point to the final choice. The earlier implementation missed the inherited PostgreSQL choice and left a false conflict.

### What a reader sees before the next scan

The lab watcher saves a fingerprint of the file metadata alongside the last processed position. A reader checks previously watched conversations in the private test folder. If the file changed, disappeared or cannot be verified, the reader withholds current answers and summaries for that group and keeps permitted history available. The watcher still has to check the transcript before the new answer can appear. The viewer retries briefly and stops after six attempts. Refresh to try again.

A change to the shared Codex index alone can come from another conversation. The reader checks which version is active for this particular thread. It never opens a transcript to answer a read. A historical `known_by` cutoff before the current UTC day uses the recorded history.

We held one conversation’s PostgreSQL row while an isolated Codex CLI wrote a change from WillowDB to AspenDB. Before this check, MCP still offered schema work based on WillowDB. With the check, the CLI finished while the lock was held. Recall and history withheld the old conclusion and schema work waited. A Rust build in another project stayed ready. After release, AspenDB had the new citation and the earlier choice pointed to it. The trial used a fixed reply over loopback and executed no build or schema changes.

The check costs a local metadata scan on reads of watched groups and may briefly hold a group for an unrelated edit in the same conversation. It cannot see a brand new conversation that has never been scanned or prevent an edit after the check. Ordinary desktop profiles stay disconnected.

## Inspect simulated capture

Greg approved retaining screened user prompts and final assistant replies. Credentials, instructions from the application, private reasoning, tool logs, attachments and anything that cannot be screened reliably stay out. Keep live capture off during testing.

The simulated transcript reader and MCP writer skip a whole message when they recognize a labeled numeric sign-in code or a pasted system or developer header. This helps prevent quoted instructions from becoming personal rules. Unlabeled and mixed letter and number codes can still slip through. Ordinary text can also be excluded. The screen runs before admission and does not scrub retained records.

Both `intake signal` and its compatibility alias `intake hook` record only turn metadata and gaps. A hook may omit evidence of an attachment, so the complete screened transcript is the sole source of text for simulated intake. A skipped user prompt can suspend an earlier dependent plan. A skipped assistant reply alone cannot change the lead’s decision. See the [current signal and transcript exercise](benchmarks/follow/README.md) and the [archived direct-hook comparison](benchmarks/capture/README.md).

The `follow-fixtures` command is restricted to a disposable test database and its own private fixture folder. It never takes a path from a hook. It checks for changed files every 150 ms, verifies the old prefix and waits for complete new records. Up to four conversations can be checked concurrently. A queued conversation keeps its place, with only the latest observed version scheduled. Each conversation has one active check at most. A blocked database row in one session no longer stops polling another session. Each read gets its own UTC receipt time unless `--at` pins a fictional clock. It accepts test files and the local fixture provider’s CLI or app-server output inside the test directory. The `fiction-exec-` prefix is reserved for these native checkpoints. Each conversation without a project retains a separate identity. To reproduce the automatic path use the [20-conversation exercise](benchmarks/follow/README.md) or run the full test suite. The [blind handoff exercise](benchmarks/handoff/README.md) checks reader behavior before and after replay.

To put the small fictional Atlas example in the running lab, use the following commands. Repeating the snapshot reuses the original source IDs.

```sh
./scripts/lab gm intake sync --project sim-atlas --session fiction-101 --at 2027-01-04T12:00:00Z < tests/fixtures/codex-lab/baseline.jsonl
./scripts/lab gm intake status --project sim-atlas --session fiction-101
./scripts/lab gm worker --drain
./scripts/lab gm recall --project sim-atlas
```

- `intake hook` accepts one synthetic UserPromptSubmit, Stop or Interrupt envelope on standard input. It ignores the supplied transcript path. An optional `--hook-output` returns an empty JSON object on success so receipts stay out of the conversation. A normal receipt reports counts after the transaction commits. A worker wakes on a PostgreSQL notification and also checks every three seconds while idle.
- `sync` takes the complete synthetic transcript on standard input. It verifies the previously accepted prefix and processes new complete lines. A partial record, missing prompt or disputed delivery holds current conclusions. A matching original can resolve a dispute. A new ID never counts as permission to switch projects. The example uses `/demo/Atlas`. The `--no-project` variant uses `/demo/Personal` and a separate reading scope for each conversation.
- Use a `sim-` project and `fiction-` session for every intake operation. Supply a fictional UTC receipt time with `--at` for signal, hook, sync and resume. `pause` skips new material. `resume` needs a complete snapshot to skip the paused interval. Late hooks without an original timestamp must wait for the transcript. The limit is 8 MiB for a standard input snapshot or one record in a watched file. The watcher streams longer files and holds current answers while it checks new material. It verifies the old bytes even if the file grew during the scan. Dialogue records are limited to 64 KiB. Larger recognized tool results can be skipped without storing them. Each admitted message is limited to 8,000 UTF-8 bytes.
- `intake forget --source-id ID` parks all admitted prompts and the reply in a simulated turn. A screened follow-up arriving during that interval stays dormant too. Replaying the transcript cannot restore them. A newly discovered exclusion permanently hides the affected source and any dependent reply from the reader, while keeping the original admitted record. A never-admitted message leaves no stored text.

## Browse PostgreSQL on this Mac

In TablePlus, open **Greg’s Memory 2027 · Read only**, choose the **browse** schema at the lower left and open **sources**. The `body` column holds original text, `claims` shows what the worker extracted and `locations` traces a source to its conversation. Each revision has a row. Summaries are rebuilt on read. The nine views reflect current data and omit forgotten and withdrawn sources from the visible source records. The profile sees all fictional lab projects. It is a convenience for the local operator and supplies no isolation between users on the same Mac account.

On a new initialized checkout, `./scripts/lab enable-reader` optionally creates the local reader role and views once. Use the socket directory printed by that command as the PostgreSQL host, port `57327`, database `gm27_lab`, user `gm_reader` and no password in this socket-only lab. The server accepts no TCP connections. The browser hides the session ID, read position and empty slots once every admitted message in a conversation is forgotten or withdrawn. A mixed conversation stays visible through its permitted messages. The optional views and grants stay out of logical lab dumps so the receiving machine can create its own reader. Leave the cluster files managed by PostgreSQL.

## Run other checks

Use `./scripts/check` after a first build. It runs format, JavaScript, Git whitespace, Clippy, database, process and restore checks offline. It fails if the PostgreSQL tests are skipped.

- `./scripts/lab serve` initializes the schema, serves the optional workspace at `http://127.0.0.1:7717/` and runs the worker. Use Ctrl+C to stop it. `./scripts/lab gm worker` runs just the worker. A capture receipt confirms durable storage. Check pending and failed counts before relying on a decision.
- After `./scripts/lab gm init`, use `./scripts/lab mcp-config` to print the local Codex entry. It launches the prebuilt server with `./scripts/lab mcp` and provides four read tools (`recall`, `trace_memory`, `review_work` and `resume_task`). Pass `--project "$project"` at startup to limit every enabled tool to that project. No command here installs a client integration or enables live capture.
- To [save a fictional final reply](docs/mcp.md#save-a-fictional-final-reply), use `./scripts/lab mcp-config --allow-write`. The printed entry launches `./scripts/lab mcp --allow-write`. Supply `conversation_id`, `message_id`, `said_on` and `final_reply` to `write_memory`. Include `project` only when the connection has no fixed project. For a conversation without a project, use an unbound writer with `"project": null` and keep the returned group ID for reading. An `accepted` receipt confirms the screened reply is queued for the worker. Retrying the same message with stable IDs returns `replayed`. Reusing the identity with a different date or text raises a conflict. An assistant suggestion cannot establish a user decision.
- `./scripts/lab gm recall` shows all groups. `./scripts/lab gm resume --task T17` checks for matching tasks across all projects. Add `--project "$project"` to narrow either command. A new task, step receipt or source withdrawal always names the target explicitly.
- `./scripts/lab test` runs the Rust suite including database and process tests in a disposable database. Plain `cargo test` skips the database-dependent tests.
- `./scripts/lab restore-check` compares a fresh dump against a disposable local restore. Pause writers during comparison. `./scripts/lab backup .local/lab.backup` creates a private archive at a new path and refuses to overwrite an existing one.
- `./scripts/lab status` checks the cluster. Stop clients and workers, then run `./scripts/lab stop` to stop the database and retain its data.

Keep local state, transcripts, client logs and backups out of Git. Only the three explicitly named synthetic transcript fixtures are tracked.
