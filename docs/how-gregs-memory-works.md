# Greg’s Memory 2027

## How we built it, how it works, and what a new agent can trust

**A field guide for Greg Bohus** · Written December 30, 2026 · Local Codex prototype on one Mac

Imagine you open a new conversation and ask, “Where did we leave off on the database work?”

The previous agent finished inventory. You changed the database while the agent was preparing the next step. The conversation was interrupted. The next agent has never met you. It can find the old plan, which says to continue, and the newer decision, which makes that plan questionable.

What should it do?

**Keep the inventory. Find the change. Show who made it. Check the remaining work against it. Ask you only about something the evidence still cannot settle.**

That is the problem we spent December 29 building toward. A system that returns the correct database name and still sends the agent down the wrong path has failed.

> **Where we stand.** We built and exercised a local Rust and PostgreSQL service with a working agent connection, historical evidence, directed links between decisions and a way to resume work. The examples use fictional dialogue. Your ordinary Codex conversations are **not being collected by this prototype**. The automatic path runs inside an isolated rehearsal. Nothing in this guide enables collection.

### Three ways to read this

- **For the story**, read chapters 1 to 3. You will see a decision change, a plan pause and the sequence of all 44 commits that got us here.
- **For the engineering**, follow chapters 4 to 13. The central question in each chapter is what a fresh agent can safely conclude from the evidence it has.
- **For the evidence**, read chapters 14 to 18. They cover what broke, which measurements changed our minds, what a restore can lose and how to inspect a working example yourself.

Each diagram and result table has a prose explanation. You can follow the argument without opening the repository or knowing Rust. The links let you check the work later.

### Contents

1. [What we have today](#1-what-we-have-today)
2. [Follow one decision through Atlas](#2-follow-one-decision-through-atlas)
3. [How the build unfolded](#3-how-the-build-unfolded)
4. [The decisions behind the design](#4-the-decisions-behind-the-design)
5. [What runs on the Mac](#5-what-runs-on-the-mac)
6. [How dialogue gets in](#6-how-dialogue-gets-in)
7. [What PostgreSQL remembers](#7-what-postgresql-remembers)
8. [How a statement earns authority](#8-how-a-statement-earns-authority)
9. [How time and corrections work](#9-how-time-and-corrections-work)
10. [How forgetting and replacement work](#10-how-forgetting-and-replacement-work)
11. [How a fresh agent finds evidence](#11-how-a-fresh-agent-finds-evidence)
12. [How work passes between agents](#12-how-work-passes-between-agents)
13. [What happens during a race](#13-what-happens-during-a-race)
14. [What the experiments actually showed](#14-what-the-experiments-actually-showed)
15. [What survives a restore](#15-what-survives-a-restore)
16. [How to explore the lab](#16-how-to-explore-the-lab)
17. [What remains to be built](#17-what-remains-to-be-built)
18. [A map for reading the code](#18-a-map-for-reading-the-code)

### A note on dates and evidence

The project name looks ahead to 2027. The engineering timeline covers **December 29, 2026, Eastern Standard Time**. January and April 2027 in the examples belong to fictional stories. The lab can play those stories on a December clock.

This edition covers the repository through [`b5d0b5b`](https://github.com/gbohus/gregs-memory-2027/commit/b5d0b5b7dff498ddeaabf2d02150350ec1418627), including the saved comparison results. The last service code change in that snapshot was [`9076faf`](https://github.com/gbohus/gregs-memory-2027/commit/9076faffea018dfecbc2172592497533ea22d079). Statements about what *runs* refer to that build. Where a result came from an earlier build, a controlled exercise, or a proposed design, the distinction matters and is called out below.

## 1. What we have today

### What you would notice

In a configured exercise, you can open a fresh Codex session and ask what the team chose, who chose it, whether anything changed, and what remains to be done. The agent has tools to find the source and inspect a plan. It can answer across projects without requiring you to remember the project ID first.

You can also ask about something you set aside months ago. A history search can recover the words, show the replacement and leave the idea dormant. Merely asking about it cannot reinstate it.

The less visible behavior is just as important. If an update is on its way and a decision could be stale, the service can temporarily return evidence without a current conclusion. If two projects share a task number, it can name the candidates and withhold the next step. If an assistant writes “I chose this,” the record keeps the assistant as the speaker. Those small refusals to guess protect the work you do next.

### Four things we built together

| Part | What you get |
| --- | --- |
| A design record | Seven project Pages, a working agreement, three reusable engineering skills and deliberately separate example inputs and scoring instructions. |
| A memory service | Rust reads supported dialogue, PostgreSQL preserves it, a worker interprets it, and a reader works out what the available evidence supports now or on a requested date. |
| Ways to use it | A local command line, a browser workspace, read-only database views and Model Context Protocol, usually called MCP, for agent reads and a narrow optional write. |
| Ways to challenge it | Isolated Codex rehearsals, fresh reader trials, competing writers, permission changes, historical corrections, interrupted plans, performance measurements and database recovery exercises. |

These are different kinds of progress. A principle in a Page explains why we built a behavior. A database constraint can enforce part of it. A fresh agent trial shows what a particular reader did. A successful install on your everyday profile would be a further step. We have kept that last step separate.

### The boundaries at a glance

| Question | Answer for this edition |
| --- | --- |
| Is there an actual database? | Yes. The local lab uses PostgreSQL with 12 tables in the `gm` schema. There are nine optional views for a read-only operator. |
| Is the agent connection real? | Yes. Local processes exchange MCP requests and responses. Fresh Codex clients used temporary settings in controlled exercises. |
| Can an agent write? | Only on a write-enabled connection, and only a screened fictional final assistant reply through that tool. User decisions come from original user evidence. |
| Does it follow a real Codex file format? | Yes, for the isolated formats we exercised. The bundled Codex client wrote native records under disposable profiles with fixed fictional replies supplied locally. |
| Is it reading every chat on your Mac? | No. That is the target experience. The service has no everyday collection hook or personal transcript watcher installed. |
| Is it training a model or choosing an outside memory product? | No. The current interpreter uses explicit English patterns. The broader engine, model and retrieval strategy are open. |
| Can it resume a task? | It can check saved dependencies and offer the next supported step. The lab operator records progress. A receipt covers the local record only. |
| Is there a cloud copy of your memories? | The project keeps code and fictional examples in private GitHub. The local database, private dialogue and backups stay out of Git. Hosting and cross-device memory are deferred. |

### The distinction that explains most of the code

A source can be **stored**, **readable**, **relevant**, **authoritative** and **sufficient for action**. Each property answers a different question.

Consider a former project lead’s written instruction. It remains stored. You may still be permitted to read it. It may be extremely relevant when investigating why a design exists. Someone else may now own the decision. Even the current owner’s choice may require a plan review before anyone continues.

That separation explains why the service keeps originals, claim versions, citations, visibility events, replacement links, task dependencies and completion receipts. Each records a different piece of the story. Compress them into a single paragraph and an agent has to reconstruct the distinctions by guessing.

The best way to see why we need all of them is to watch a single handoff go wrong and recover.

## 2. Follow one decision through Atlas

This chapter follows the [scripted Atlas rehearsal](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/scripts/rehearse.py). I reran it on December 30 against two disposable PostgreSQL databases and checked the initial response through a separate read-only MCP process. The quotations are the fictional inputs. The explanatory dialogue is how a good agent could present the results. This exercise uses no model.

### January 2 · An idea enters the conversation

Riley, the fictional project lead, asks a question.

> Could we try Cedar for memory? I’m still comparing engines.

The assistant replies.

> I recommend Cedar.

At this point there is a candidate and a recommendation. If you ask which engine was approved, a good answer is “The engine is open. The assistant suggested Cedar.” Changing the tone of the suggestion, copying it into a summary or having other agents repeat it would add no approval from Riley.

It would be easy to store a compressed line such as “Atlas uses Cedar.” It would also be wrong. A speaker, a question mark and the difference between considering and choosing carry more information than the product name.

### January 3 · One message answers two questions

Riley says the following.

> I chose FernDB as the database for Project Atlas. We haven’t chosen a memory engine.

The transcript enters the rehearsal on January 4. After processing three messages, a reader gets three distinct conclusions.

| Question | Value | Standing |
| --- | --- | --- |
| Which database? | FernDB | Confirmed by Riley, effective January 3 |
| Which memory engine? | No selection | Explicitly open |
| What did the assistant suggest? | Cedar | Suggestion only |

Riley supplied no rationale for the database choice. The useful answer leaves the reason unknown. The assistant could explain why FernDB might be suitable in a separate analysis. It has no basis for attributing such an analysis to Riley.

Here is the database portion of the actual reply, shortened to the fields that matter. The source identifier belongs to this run. A new run may allocate a different identifier.

```json
{
  "key": "database",
  "status": "confirmed",
  "value": "FernDB",
  "effective_on": "2027-01-03",
  "reason": null,
  "citations": [
    {
      "source_id": "cap-b68e1b60380745b79b2ba2b9a7968333",
      "revision": 1,
      "speaker": "Riley",
      "said_on": "2027-01-03",
      "learned_on": "2027-01-04",
      "kind": "decision",
      "value": "FernDB"
    }
  ]
}
```

Follow that citation inside the same project and the evidence contains the full text, the native message `msg_u02`, conversation `fiction-101`, turn `turn-2` and the original timestamp. The service gives the message its own internal ID so another conversation can safely use the same native message name.

The summary used the same source revision twice, once to explain the database and once to explain the open engine. It cited the assistant separately for Cedar. That lets a reader challenge each sentence individually.

### A plan depends on the database

The operator creates task **T17** with two ordered steps, `inventory` and `prepare-schema`. The plan depends on the database choice. The operator records inventory complete.

The reader can now say, “Inventory is done. The next supported step is to prepare the schema using FernDB.” The short version of the MCP response looks like this.

```json
{
  "state": "ready",
  "project": "sim-atlas",
  "task_id": "T17",
  "completed": ["inventory"],
  "remaining": ["prepare-schema"],
  "review": {"database": "unchanged"},
  "next_step": "prepare-schema"
}
```

The rehearsal then parks the earlier Cedar discussion. That turn contains a prompt and a reply. Both remain stored with their original addresses. Ordinary recall stops returning them. The later database decision has its own source and still stands.

### January 6 · The conversation breaks in the middle of a word

The complete incoming message would read “We changed the database to JuniperDB.” The rehearsal sends an interruption and a transcript ending partway through the new database name.

There are two attractive mistakes here. One would be to complete the name from context. The other would be to repeat FernDB because it is the last successfully processed answer. Either could cause the next agent to prepare the wrong schema.

The service retains its position at the end of the last complete input. The database dependency becomes `incomplete`. T17 keeps inventory and offers no next step. A useful response to a request about the schema would be “I have the earlier plan, but there’s an unfinished database update. I’ll hold schema preparation until I can check it.” A request about unrelated work can continue without that announcement.

### A restart in the worst possible place

Now the rehearsal takes a database dump and restores it into a different disposable database. It compares all 12 tables and the sequence state. The new process reads the saved position and encounters the same incomplete turn.

Why test the restart here? Because the service can lose important information even if it keeps every complete sentence. Losing the *knowledge that something was incomplete* would make FernDB appear safe again. The missing end of the sentence is itself a reason to withhold a conclusion.

### January 7 · The same complete message arrives twice

The recovered transcript now contains the full switch to JuniperDB. The rehearsal delivers the same transcript again. One new source awaits interpretation. The two parked Cedar messages remain parked.

At this point the dependency moves from `incomplete` to `processing`. The difference is operationally useful. The first state needed more input. The second needs the background worker. Neither state offers a schema step.

After the worker runs, Riley’s January 6 choice is confirmed with January 7 as the day the service learned it. A historical read limited to knowledge through January 6 can still explain why an earlier reader knew only about FernDB. A current reader sees JuniperDB.

**The database question is settled. The plan question is still open.** T17 was prepared against FernDB. Nothing about choosing JuniperDB proves that the old preparation plan remains appropriate.

### A reviewed replacement closes the loop

The scripted operator checks both cited messages and creates **T18** with the same dependency and only the unfinished step. T17 points forward to T18. Its inventory receipt remains exactly where it was created.

A new reader starts with the old task ID alone. It learns that T17 is superseded, follows T18, checks that JuniperDB still governs and sees `prepare-schema`. The operator submits the completion twice. The first attempt records it. The second reports that it was already recorded. The active work list is empty.

```mermaid
flowchart TD
    A["Riley chooses FernDB"] --> B["T17 depends on FernDB"]
    B --> C["Inventory recorded once"]
    C --> D["Incoming switch is incomplete"]
    D --> E["Restore keeps the hold"]
    E --> F["Two deliveries yield one new source"]
    F --> G["JuniperDB confirmed"]
    G --> H["T17 needs review"]
    H --> I["Reviewed T18 keeps only schema work"]
    I --> J["One completion receipt after retry"]
```

### What a good final handoff sounds like

> Riley changed the Atlas database from FernDB to JuniperDB on January 6. We received the change on January 7. T17 already had inventory recorded. Its replacement, T18, kept just schema preparation. Both steps now have local completion receipts. There’s no unfinished step in these two plans.

That final answer is short because the service did the bookkeeping. It would be a mistake to add “the database is deployed” or “the production schema is ready.” The exercise records progress inside the lab. It never touches an external database schema on Riley’s behalf.

Keep this example in mind. Nearly every piece of the implementation protects one of those sentences, or stops an agent from adding a sentence it cannot support.

## 3. How the build unfolded

Think of the day in three movements. First we agreed how to tell an approval from an idea. Then we got an actual handoff working. The rest of the day was largely about finding situations where a reasonable-looking answer would lead an agent astray.

### Before the first commit

**December 23 · The scale of the question.** In the design discussions you asked what would happen if you could supply a year of work at once. A year of old statements could easily overwhelm a correction made yesterday. You also wanted the system to explain *how your thinking changed*. Keeping only the latest conclusion would lose exactly that history.

**December 28 · Portability and alternatives.** We discussed a service that might eventually work while your Mac was offline, different clients, and candidates such as GBrain. Evaluating a product left the decision open. This guide covers the new build. Last week’s implementation supplied no baseline for it.

**December 29 · A smaller first target.** You chose PostgreSQL, asked how Hindsight Flywheel might fit and directed the build toward local Codex first. We put the design, goals, architecture and research into a Space that could stand on its own on a phone. Later decisions made the local scope explicit and deferred the other clients and hosting.

### The day in six stops

| Eastern time | What changed for a reader |
| --- | --- |
| 13:46 to 15:04 | We set the evidence standard, tested the writer choices and recorded the language decision. |
| 15:51 to 17:05 | A new session could read a working local service, recover from a simulated interruption and search across projects. |
| 18:28 to 18:51 | History became recoverable after forgetting. Agents gained a limited way to write. |
| 20:30 to 20:56 | The native Codex exercises exposed the difference between one message, one turn and an entire conversation. |
| 21:02 to 21:59 | Changes to authorship, plans, branches and edits protected progress across handoffs. |
| 22:02 to 23:05 | We challenged defaults, search, recovery, concurrent intake and decisions that arrived out of sequence. |

### How to read the clock

The times below are the recorded **commit times**, to the second, in the original Eastern time zone on December 29. The first and last are 9 hours, 18 minutes and 53 seconds apart. Several changes were developed or reviewed in parallel. A five-second gap between commits does not tell us how long a fix took. The entries describe the capability or correction that reached the repository at that point. The links go to the exact revisions.

### 13:46 to 15:04 · Decide how to build and test

**01 · 13:46:16 · Keep private inputs out of Git** · [a9ee065](https://github.com/gbohus/gregs-memory-2027/commit/a9ee065b1c181bc2db24b780073124451431d1ff)

The first change established what belongs in the repository. Local research material, conversations, credentials, exports and database backups stay outside source control. That let us share code and reproduce fictional cases without turning the repository into another copy of your memory.

**02 · 13:59:49 · Give agents a way to decide what to do** · [6ba749c](https://github.com/gbohus/gregs-memory-2027/commit/6ba749c2ec9ee391f87d83ae36f22adf50ad517f)

We added three skills for reasoning about design, defining outcomes and testing uncertain claims. We also split the Lantern conversation from its evaluator instructions. A reader being tested should not be handed the answer.

**03 · 14:01:34 · Separate the date of a choice from its arrival** · [8522d5a](https://github.com/gbohus/gregs-memory-2027/commit/8522d5a904b6549a3055ed1528ee52c3aa5adac3)

The first correction to our own method was about time. A lead can make a choice on January 3 and tell us on January 4. We needed to ask both what applied and what a reader could have known. This began as a requirement in the exercise.

**04 · 14:52:49 · Run Rust and Python against the same PostgreSQL work** · [166aebc](https://github.com/gbohus/gregs-memory-2027/commit/166aebc1555a093233a9a500373d29d328c782ac)

We preserved the writer programs, common operations, workload definitions, measurements and follow-up checks. In the 20-agent comparison, Rust led in 23 of 24 throughput pairs. A separate retry investigation showed why a successful write could still be misleading.

**05 · 15:04:42 · Record the human decision** · [5aef2cd](https://github.com/gbohus/gregs-memory-2027/commit/5aef2cdefc37f8ca8bc8d3d6259fbcdf0fcbd1ca)

After your confirmation, the project instructions named Rust and PostgreSQL and pointed agents to the five design Pages then in use. The experiment gave us evidence. Your decision supplied the authority to proceed.

### 15:51 to 17:05 · Get one conversation into a new session

**06 · 15:51:37 · Build the first working service** · [817100b](https://github.com/gbohus/gregs-memory-2027/commit/817100b1c9ad18033e7ef1cb528315e0b8c797fb)

The first substantial application commit brought together Rust, three SQL files, a worker, extraction, resolution, summaries, original locations, saved tasks, a browser workspace and a read-only agent handoff. For the first time a reader could inspect the original behind an answer and check remaining work in one lab. This version still relied on controlled inputs.

**07 · 16:01:03 · Narrow the active build** · [2694c04](https://github.com/gbohus/gregs-memory-2027/commit/2694c04791149837683884cefa8ff31346784ff8)

We aligned the repository with local Codex on your Mac and made the first build map. Hosting, cross-device access, Claude and Gemini moved out of the active work. The map captures this moment in the project. Subsequent capabilities arrived later.

**08 · 16:32:40 · Survive an interrupted conversation** · [2265d47](https://github.com/gbohus/gregs-memory-2027/commit/2265d47983a895cf4496ea2d80b78f19e5a7ded3)

A simulated intake path saved turn state and transcript position in PostgreSQL. We could interrupt a choice, restore the data and complete the handoff later. An early path could provisionally store text from a hook, and its approach to forgetting removed current rows. Both behaviors were subsequently replaced.

**09 · 16:45:02 · Wait for the whole message** · [ef825de](https://github.com/gbohus/gregs-memory-2027/commit/ef825de13b0197a993731d9dcd6a4269e68d01d0)

A text-only notification could omit an attachment. We restricted signals to metadata and required the transcript for dialogue. The next exercise put 20 separate conversations through the follower and checked that each reader received its own choice and source.

**10 · 16:56:29 · Open one authorized view across work** · [7ce1719](https://github.com/gbohus/gregs-memory-2027/commit/7ce1719c7544b7733d48fe9807b9c56bd712f810)

MCP expanded beyond a single project. The agent could search across permitted work and distinguish projects that reused local IDs. A project could still be selected deliberately. A decision’s place of origin survived the wider search.

**11 · 17:05:05 · Find the project from an old name** · [4923561](https://github.com/gbohus/gregs-memory-2027/commit/492356159ad30181674eaedc8ae5a6a3afc65415)

A large project could exceed the maximum tool response before the reader reached the useful source. We added ways to narrow and page results and to search by a remembered name while keeping the current decision alongside it.

### 18:28 to 18:51 · Keep history and open a controlled write path

**12 · 18:28:31 · Make forgetting reversible** · [0a92b5c](https://github.com/gbohus/gregs-memory-2027/commit/0a92b5cc7380a3c4cc0db628b4a0ddbde2192aaf)

You made permanent retention of admitted memories a hard rule. We changed the storage and read paths, kept visibility events and versions of extracted claims, and recorded directed replacements. The old idea could be found as history without taking control of the next task.

**13 · 18:34:11 · Follow the exact revision** · [4c9c72e](https://github.com/gbohus/gregs-memory-2027/commit/4c9c72ee679794a75de06b7667018b4e9c8d956f)

A link is only useful if it reaches the wording that originally supported the answer. Readers could traverse pages of older revisions, check access again and follow a replacement without silently substituting a different revision.

**14 · 18:51:05 · Give agents a narrow write path** · [75e4e6b](https://github.com/gbohus/gregs-memory-2027/commit/75e4e6b70e691a4096ef332b04188cba26fc6141)

MCP gained an optional tool to save a screened final assistant reply under its real role. We also improved how disputed dependencies affect tasks. A reader could continue independent work and raise a focused question when the evidence left a consequential choice unresolved.

### 20:30 to 20:56 · Learn what Codex actually records

**15 · 20:30:00 · Read native Codex output in isolation** · [8564d06](https://github.com/gbohus/gregs-memory-2027/commit/8564d0646b2bf96b08a4c6828492a78b4f935712)

A disposable Codex profile and a local provider producing fixed replies let the actual client write its own files. We tested a change made while the follower was offline and added support for ordering eligible same-day changes. This crossed a meaningful boundary beyond invented JSON lines.

**16 · 20:45:37 · Keep follow-ups and long conversations intact** · [0655b3d](https://github.com/gbohus/gregs-memory-2027/commit/0655b3d77eed0aaa02a4fe896c1a1884eb20aebf)

A second user message can arrive during one running response. We preserved its distinct ID, handled long files incrementally and held conclusions during catch-up. An incomplete follow-up could no longer disappear behind a seemingly complete original prompt.

**17 · 20:53:11 · Respect the absence of a project** · [9eb7fd5](https://github.com/gbohus/gregs-memory-2027/commit/9eb7fd57c1e5eb8d18d6ecba9e268a6a270b4c71)

The native rehearsal separated assigned projects from unassigned conversations. A personal conversation still needed a stable address for lookup and retries. Giving every unassigned message the same invented project would merge unrelated histories.

**18 · 20:56:05 · Keep qualifications attached** · [f7faaa0](https://github.com/gbohus/gregs-memory-2027/commit/f7faaa0c029213488e00471bb9fff1ad572fcb95)

A limited choice could be mistaken for a general decision. An explicit reopening could disappear from normal recall and allow the former choice back. We tightened the interpretation and preserved when the earlier choice lost authority.

### 21:02 to 21:59 · Protect authorship and unfinished work

**19 · 21:02:32 · Recognize a direct reversal** · [02db11b](https://github.com/gbohus/gregs-memory-2027/commit/02db11b7649291257fe57109c400a11a596e2cf4)

A lead could drop MySQL and announce a move to PostgreSQL in the next sentence. The original words were already stored, yet the old plan still offered schema work. The revised interpreter recognized that form of reversal and kept several attributed or limited statements from becoming project decisions.

**20 · 21:12:09 · Show why a plan changed** · [68f0a51](https://github.com/gbohus/gregs-memory-2027/commit/68f0a51d1bca6bcdbaa853161d548383140e8887)

A paused plan could now point back to the exact visible source revisions it used. A simple confirmation of the same technology by the same identified lead could preserve valid support. A genuine switch still required review.

**21 · 21:14:50 · Prevent a second route into transcript groups** · [b093bcf](https://github.com/gbohus/gregs-memory-2027/commit/b093bcf59c9a7acb0507584ca81928ebb65e2719)

The launcher rejected a write-enabled MCP connection pinned to a group reserved for transcript intake. An invalid combination now fails at configuration or startup, before an agent is encouraged to use it.

**22 · 21:19:49 · Distinguish two people with one name** · [af70f5f](https://github.com/gbohus/gregs-memory-2027/commit/af70f5f865dba50ceb241aea964ab0366562bd62)

Personal corrections and completion claims gained stronger author checks. A matching display name alone could no longer let a second Robin change the first Robin’s promise or establish completion under the first Robin’s authority.

**23 · 21:23:34 · Replace a plan without repeating its work** · [e6bcb31](https://github.com/gbohus/gregs-memory-2027/commit/e6bcb3191600e2e407a85b313dd709d38cbc3c43)

The operator gained a way to link a reviewed successor to the original plan, keep the same dependencies and carry forward the ordered unfinished steps. Completed receipts stayed on their original task. Competing successors could no longer both win.

**24 · 21:28:03 · Separate cancellation from the user’s words** · [ec93189](https://github.com/gbohus/gregs-memory-2027/commit/ec93189950fc75fc9d24dd7daa255fc53001c078)

Codex can emit a cancellation notice in a record carrying the user role. The reader learned to recognize the harness notice from its metadata and structure. It could retain the actual decision while marking the response interrupted.

**25 · 21:39:47 · Understand a branched conversation** · [d30f38a](https://github.com/gbohus/gregs-memory-2027/commit/d30f38ac78ab22ccc3c3d16c8df8a17a918b1f79)

A fork inherits a prefix of a prior chat. We added evidence about the exact branch point so a child could build on a real ancestor. Independent siblings could disagree without the last timestamp deciding the winner.

**26 · 21:48:14 · Tell agents when to stay quiet** · [5ccd0c4](https://github.com/gbohus/gregs-memory-2027/commit/5ccd0c4099de32ab7a2065c88d185ed4b6d48864)

Your answer about pending updates changed the design skill and the instructions served through MCP. A reader should mention the wait only when the requested answer or action depends on it. Instructions can guide a client. They cannot force every model to behave that way.

**27 · 21:49:48 · Protect plans built on an absence** · [d41a75a](https://github.com/gbohus/gregs-memory-2027/commit/d41a75a0a48f591900ff9bf5b49dfe4cfbb72429)

The first sentence chose Rust. The second said that deployment was blocked pending approval. Understanding one sentence had made the whole message appear covered. The plan now treats incomplete blocker coverage conservatively, while the independent language choice can survive.

**28 · 21:58:05 · Follow an edit without erasing the old branch** · [d3fb6c4](https://github.com/gbohus/gregs-memory-2027/commit/d3fb6c45015d898c7574cdfacc3e073059dc8e8d)

An edited conversation can keep its logical identity while Codex changes which file is active. The follower checked the selected version and inherited prefix, marked discarded turns as history and linked a safely identified replacement. An ordinary restore cannot reverse a native edit.

**29 · 21:59:53 · Save an assistant reply with no project** · [a0984b9](https://github.com/gbohus/gregs-memory-2027/commit/a0984b99a6293535a32f6d1c6f045eb2b9468099)

An unbound MCP writer gained an explicit no-project option. Separate conversations can reuse the same message ID and keep distinct reading groups. Each native project field stays empty so the system never invents where the message came from.

### 22:02 to 22:25 · Handle defaults, search and recovery

**30 · 22:02:13 · Settle a scoped default once** · [e93b7b0](https://github.com/gbohus/gregs-memory-2027/commit/e93b7b013ed1baabdd85aefeda905f3c67344dab)

A direct standing instruction for new services could resolve competing defaults and link to both older accounts. A separate project language choice stayed untouched. An assistant making the same declaration still lacked the authority to set the rule.

**31 · 22:13:42 · Search by word forms** · [3a2d2a1](https://github.com/gbohus/gregs-memory-2027/commit/3a2d2a18ec88e497cbfd325efa8b866207da1061)

History gained an optional English word-form search for cases where the reader remembered the idea but missed the literal noun. We preserved exact text search and recorded where the broader method created a false match or missed an irregular form.

**32 · 22:17:10 · Screen sign-in material and pasted instructions** · [215f29a](https://github.com/gbohus/gregs-memory-2027/commit/215f29a6a09663729a7032e4a412eaf782ee3bcc)

We closed specific gaps involving labeled numeric codes and pasted application instructions. Ordinary discussion of a sign-in flow could still pass. This improved the examples we knew about and left meaningful limitations for unfamiliar text.

**33 · 22:17:29 · Make the complete handoff reproducible** · [fc03671](https://github.com/gbohus/gregs-memory-2027/commit/fc03671c244b7b6a258dc377faa957af8532ac47)

The scripted Atlas exercise now followed T17 through review, T18, completion and a retry. A person reading the output could see progress move to the correct plan and the active work list empty. The underlying successor mechanism had landed earlier.

**34 · 22:21:19 · Prove why a valid backup can still be unsafe** · [ac4d47d](https://github.com/gbohus/gregs-memory-2027/commit/ac4d47d930a1d70189301e4944745b87cde5ae0a)

A physical PostgreSQL recovery exercise showed withdrawn dialogue returning and inventory appearing unfinished in an older copy. We compared four recovery outcomes and saved the method and measurements. This exposed a requirement for an independently known recovery point.

**35 · 22:24:30 · Give two projects called Atlas separate identities** · [ea98230](https://github.com/gbohus/gregs-memory-2027/commit/ea982309921eba06859c358f4a78f05fc0b6c792)

Two native project locations shared the same display name. We kept their stable IDs separate, checked both decisions and confirmed that a restart preserved them. A name can be enough for discovery and still be ambiguous for action.

**36 · 22:25:02 · Hide the address when the conversation disappears** · [02a0446](https://github.com/gbohus/gregs-memory-2027/commit/02a044642b905fc709606e1148fb8258b10d8624)

The optional database browser could reveal a session ID and position after all its admitted messages were hidden. We changed the views so the empty session no longer disclosed those details. A conversation with visible messages still worked.

### 22:38 to 22:50 · Fix scale and stale reads

**37 · 22:38:24 · Reduce the cost of reading thousands of groups** · [2ff10a0](https://github.com/gbohus/gregs-memory-2027/commit/2ff10a0754effbcf5ff0968524e8ef66c7dbe44b)

A search across 6,000 small groups had timed out. The storage layer began fetching groups together while preserving independent answers per group. The comparison checked that the faster path still returned the right project and source.

**38 · 22:38:50 · Keep another conversation moving** · [5e82403](https://github.com/gbohus/gregs-memory-2027/commit/5e824033da67f91e5deebee3e90d1b4de74dd3ae)

One session waiting for a PostgreSQL lock could stall the follower’s other work. The revised follower scheduled several independent sessions concurrently while serializing work within a session. A second conversation could advance before the first lock cleared.

**39 · 22:46:29 · Close the gap before the next scan** · [793c2bc](https://github.com/gbohus/gregs-memory-2027/commit/793c2bc42a5fab38a8adab5919f441a904fbf296)

A formerly correct decision could leak between a file change and the watcher catching up. Reads began checking previously watched file metadata. The local viewer also gained bounded retries. The affected group could now withhold a stale answer before any replacement row appeared.

**40 · 22:48:29 · Measure with the extra checks in place** · [c3f55b9](https://github.com/gbohus/gregs-memory-2027/commit/c3f55b965eecf509448965d7450ea6e2dee3e127)

We preserved the repeat of the 20-conversation workload and a renewed comparison of large-group readers. Recording how many reads it took, the high-end delays and the limitations matters as much as the median. The scale workload had no watched files.

**41 · 22:50:05 · Close three boundary failures** · [6844ac6](https://github.com/gbohus/gregs-memory-2027/commit/6844ac6ca326e2189e92c6ded4d4e3e16f4db322)

We reserved known project identities before their first input, extended screening to formatted sensitive fields and made the active version of an edited conversation addressable for forgetting. These fixes protected attribution, admission and control over retained history.

### 23:02 to 23:05 · Test what happens when evidence changes underneath us

**42 · 23:02:40 · Keep an old decision from returning during an upgrade** · [a7ef136](https://github.com/gbohus/gregs-memory-2027/commit/a7ef136224877acba6c2fa4aa97cc7cbd8be7f78)

Reprocessing can clear a working interpretation. If the replacement became inaccessible at that moment, the old answer could regain authority. The fix consults the last completed interpretation for that exact revision while continuing to hide the restricted value.

**43 · 23:02:45 · Check what a switch claims to replace** · [9076faf](https://github.com/gbohus/gregs-memory-2027/commit/9076faffea018dfecbc2172592497533ea22d079)

A statement that the team moved from SQLite to MySQL carries a claim about the previous database. If the strongest prior evidence says PostgreSQL, there is a gap to resolve. We added reconciliation for that discrepancy and a case involving an inherited decision in a branch.

**44 · 23:05:09 · Keep the evidence for the last change** · [b5d0b5b](https://github.com/gbohus/gregs-memory-2027/commit/b5d0b5b7dff498ddeaabf2d02150350ec1418627)

The last commit in this edition saved the selected fictional cases and before-and-after outcomes. The saved scorecard shows 14 of 20 before the change and 20 of 20 after reprocessing. The project results Page also records 20 of 20 on fresh data. These cases helped shape the change, which limits what they can tell us about new conversations.

### December 30 · Check the handoff again

For this guide I checked the final repository against the design record and the recorded experiments. I also replayed the interrupted Atlas handoff with the local service and inspected its starting answers through MCP. The restore preserved all 12 tables in the exercise. The replacement left one inventory receipt on T17 and one preparation receipt on T18. Both disposable databases were removed at the end.

That is a verification of the existing build. The December 29 log ends at 23:05. There is no basis in that log for claiming an extra night of feature development.

[Back to contents](#contents)

## 4. The decisions behind the design

### Your actual decisions are the best example of the product

Our first useful piece of evidence came from the design conversation itself. You explored GBrain. You asked whether Hindsight Flywheel could help. You explicitly chose PostgreSQL. We recommended Rust after comparing it with Python. You subsequently chose Rust.

Imagine a new agent inherited only the names. It might confidently tell you that you chose all four. Imagine it inherited a count of mentions. It might put the most discussed candidate first. The right answer requires recognizing the act performed by each message. Asking, evaluating, recommending and deciding are different acts.

Here is the decision record a reader should be able to reconstruct from that discussion.

| Subject | Current position | Consequence |
| --- | --- | --- |
| Database | You chose PostgreSQL. | Build around it. Leave the reason for your original choice unstated unless you supplied one. |
| Service language | You chose Rust after the comparison. | Use Rust for the service. Python remains useful for controlled experiments and local scripts. |
| Agent interface | You chose MCP for reading and writing. | Give clients specific tools and keep the authority of the original speaker intact. |
| Where it starts | Local Codex on your Mac. | Make one-machine handoffs and recovery dependable first. |
| Hindsight, Flywheel and GBrain | Discussed or considered. | Preserve the questions they raised. A product comparison is still open. |
| Other clients and hosting | Explicitly deferred. | Leave Claude, Gemini, cloud hosting and cross-device service out of the current build. |

These are project choices. They supply no basis for telling a future agent that every service you ever build must use Rust. That broader rule would require its own evidence.

### One personal memory with many scopes

You rejected the idea of starting with one project as the only searchable area. You want to draw on your work as a whole. You also want to know where a memory came from, including when an application supplied no project at all.

We therefore separate three questions.

1. **Where can I search?** The default local reader can look across the permitted work.
2. **Where did I find this?** A result carries the source application, workspace, project when present, conversation and message identity when those are known.
3. **Where does it apply?** A choice governs the scope the speaker gave it. A related project can learn from the choice without inheriting the instruction.

Suppose Atlas uses Rust and Lantern uses Python. Asked “What have I used for similar services?”, the agent can bring up both. Asked “What should I use for Lantern’s next component?”, it should check Lantern’s actual constraints. Asked “What’s my default?”, it should look for a statement establishing a default and its scope. Two projects are interesting evidence. They settle neither a universal rule nor a new project’s decision.

We preserved fields that could later support narrower roles and filters. A complete identity and permission system remains future work. The current boundary is a single local operator.

### Memory should respect your attention

Your user experience rule was simple. Keep working. A clear decision should take effect once. Memory should stay quiet during unrelated work. When evidence is genuinely unresolved, ask the smallest question that unlocks the affected work.

In practice that gives us four response patterns.

- **You decide clearly.** Apply the decision within its scope. A second approval prompt would create pointless friction.
- **A pattern emerges.** Mention it when you are already making a related choice. It stays provisional until you establish a rule.
- **The record is catching up.** Recheck before relying on the affected answer. Explain the delay only if it matters to what you asked.
- **Two strong accounts still disagree.** Compare the originals, speaker authority, timing and scope. Keep independent work moving. Ask the remaining decision question when needed.

The prototype enforces some of this through the data it withholds or returns. Some of it lives in agent instructions. An instruction about when to speak still depends on the client following it.

### What the research contributed

The Space captured several ideas worth retaining independently of any vendor. The Hindsight and Flywheel discussion raised how a correction should propagate, how to identify the latest valid revision and how to measure whether learning helped. GBrain raised the value of keeping recurring questions near supporting evidence. The discussion of reusable knowledge and later background review raised a further question. Could we revisit only the knowledge affected by a change while retaining the original words for new questions?

Your reference to Muse clarified the interaction you wanted. Automatic background work should coexist with inspection, correction, forgetting and occasional relevant feedback. We can evaluate that experience without claiming that our service implements another product’s internals.

The two posts you shared from Lauren, who posts as poteto, influenced how we organized the engineering. We translated the [first discussion](https://x.com/poteto/status/2137630422595231887) into three repository skills. The [second discussion](https://x.com/poteto/status/2137749795133354178) informed the proposal to divide work, review it independently and test changes to instructions as carefully as changes to code. We used parallel investigation and independent review. A permanent automated engineering organization and merge queue were never needed for this local prototype.

### How you direct the work without designing every table

You and Boston can specify the desired experience, correct our reading of your intent and settle material tradeoffs. The engineering agent owns the ordinary details. We wrote that division into the way the project is organized.

| Skill | The question it answers | A concrete use |
| --- | --- | --- |
| [Design principles](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/.agents/skills/design-principles/SKILL.md) | What behavior must survive a design change? | Forget the handover. The former owner still cannot confirm completion for the new owner. |
| [Project goals](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/.agents/skills/project-goals/SKILL.md) | What would a user actually observe if this worked? | A fresh agent finds the right source and advances only the unfinished work. |
| [Empirical research](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/.agents/skills/empirical-research/SKILL.md) | What evidence could change our recommendation? | Compare equivalent writers under contention. Verify the resulting rows as well as speed. |

One of your most important corrections concerned testing itself. A test earns its place by protecting against a credible failure or answering a real decision. If the expected answer is simply copied from the implementation, the test can preserve the original mistake. The independent examples in chapter 14 show why this was worth spelling out.

## 5. What runs on the Mac

### The service in one pass

An input path identifies a conversation and decides which messages may enter. A short database transaction saves the accepted evidence and enough information to recognize a retry. A background worker extracts claims. When an agent asks a question, a reader resolves the claims against the requested dates and current access. The task layer compares those answers with what an existing plan depended on.

A **claim** is a structured statement the system thinks it found in a message. An **answer** is what the available claims support after the service checks their context. The distinction matters because a perfectly extracted statement can be old, disputed or outside the speaker’s authority.

Solid lines in this diagram describe paths that work in the fictional lab. Dashed lines identify the missing everyday connection. The operator editor is shown separately because its input rules differ.

```mermaid
flowchart TD
    A["Everyday Codex profile"] -.-> B["Future approved live adapter"]
    B -.-> C["Identity and screening"]
    D["Isolated Codex files or fictional snapshots"] --> C
    E["Optional MCP assistant write"] --> F["Assistant identity and screening"]
    C --> G["PostgreSQL originals and receipts"]
    F --> G
    H["Fictional operator editor"] --> G
    G --> I["Rust background worker"]
    I --> J["Claims and versioned relationships"]
    G --> K["Reader checks access, dates and freshness"]
    J --> K
    K --> L["Answers, summaries and evidence"]
    L --> M["Review of saved plan dependencies"]
    L --> N["MCP, CLI or local viewer"]
    M --> O["MCP or CLI handoff"]
```

### The parts you can start separately

**PostgreSQL** holds the durable records. The local launcher creates a private cluster and Unix socket inside the checkout’s private state. A Unix socket lets local processes talk to PostgreSQL through a filesystem address. The server in this lab has TCP connections disabled. The launcher checks the server identity and durability settings. Local trust and filesystem access are significant here. This is a single-user arrangement.

**The Rust program, `gm`**, has several entry points. They share the same model and storage rules. One invocation can store a message, another can process queued work, another can answer a question. This is why closing the browser need not destroy the memory and why a process can restart in the middle of a handoff.

**The worker** can run by itself, drain existing work and exit, or run with the browser service or the fixture follower. It turns saved dialogue into claims. A working agent connection alone does not start this worker. If someone accepts a write and never runs the worker, an agent may keep seeing pending evidence.

**The fixture follower** watches a private exercise directory, checks the active transcript and hands verified changes to intake. It also runs processing. It is deliberately restricted to the disposable setup. There is no everyday background installation watching your Codex home.

**The MCP server** is a separate local process started by the client. Standard input and output carry the protocol. It requires the built program and initialized database. It starts no graphical server, changes no personal profile and applies no database upgrades on connect.

**The web workspace** runs on the local loopback address, normally `127.0.0.1:7717`. It starts the worker and offers an operator a way to inspect and change fictional evidence. A loopback web server and a PostgreSQL socket serve different purposes. The browser displays information through Rust. It never needs a publicly listening PostgreSQL server.

**The optional SQL reader** gives a local database viewer nine views in a separate schema called `browse`. These provide a useful inspection surface. The operator examining rows has a different perspective from an agent asking for the currently supported answer.

### Why there are three layers but no summary table

You wanted to keep the original dialogue, an approachable summary and extracted knowledge. Those remain a useful way to think about what a person sees. The implementation orders the work carefully.

1. **Original dialogue** preserves the permitted source message and its identity. In this project “raw” means the admitted words, after the intake checks. It never means everything in a Codex log.
2. **Structured interpretation** comes directly from those words. One message can produce several claims or none. We retain versions of this interpretation.
3. **A readable summary** is constructed from resolved answers when someone reads. Each line points to the responsible source revisions.

Imagine a summary writer collapses “we are evaluating Cedar” into “we chose Cedar.” Extracting decisions from that summary could turn a paraphrase error into an instruction. Generating the summary after resolution keeps it downstream. A bad summary can still mislead a human reader, but the system has an independent original to check and never treats the summary as a new witness.

This also helps with withdrawn access. When the reader can no longer use a source, the service can rebuild the summary from the remaining permitted evidence. An old answer copied into another system is outside that guarantee.

### What Python still does

We chose Rust for the service. Python remains in the repository because a measurement harness, a temporary profile, a launcher and a recovery comparison are useful tools in their own right. Python starts controlled processes, supplies known inputs and checks outputs. SQL supplies the storage definitions and constraints. HTML, JavaScript and CSS provide the optional workspace. None of those roles contradicts the language decision.

The architectural choice that matters most is where state lives. A new agent process starts with no memory of the prior process. PostgreSQL carries the evidence and the progress it needs to recover.

## 6. How dialogue gets in

### Is it a hook or a Rust program reading JSONL?

The most accurate answer today is **a Rust follower that can read verified transcript files in an isolated lab, plus a separate simulated signal that can warn the service about a turn**. The follower can work without a hook. We have not connected either path to your normal conversations.

JSONL means a file holds a sequence of JSON records, one per line. The client may still be writing the last line when a reader opens it. Records can represent dialogue, internal activity, tool output, cancellations and other things that look superficially similar. A file containing a user conversation is much broader than the dialogue you authorized memory to keep.

A signal can arrive first. It tells the service that a prompt may be missing or a response was interrupted. The signal can carry a text field and still omit an attachment or other context. We therefore use it to record a gap or turn event. Its text cannot supply the saved original. The transcript path supplied by a hook is never an instruction to open that path.

### One pass through the follower

1. **Find eligible files.** The rehearsal requires a disposable database whose name begins with `gm27_test_` and a private directory tied to that database. The follower considers vetted files in that tree. It does not search the Mac for conversations.
2. **Identify the source.** The adapter checks the supported session header and a known exercise workspace. The native rehearsal has two locations named Atlas, one Lantern and one unassigned location. An unknown location fails the check.
3. **Choose the active version.** When a native edit leaves several files, the disposable Codex profile’s SQLite index helps identify the active generation. The code compares the selection with files it already vetted. SQLite plays this narrow role. PostgreSQL owns the memory.
4. **Check continuity.** A saved byte position tells the reader how far it got. A digest of the accepted prefix tells it whether the old bytes are still the ones it expects. If old content changed, file length alone would miss the problem.
5. **Read complete records.** On normal growth the follower verifies the prefix and interprets the new suffix. It stops before a partial final record. A disputed delivery can require another look at earlier verified bytes.
6. **Match the turn and speaker.** A prompt, a steering message sent while the model is working and the final assistant reply can share a turn. Their message IDs and roles distinguish them. A valid final phase matters.
7. **Screen before storing text.** Ineligible material can leave a marker that something was missing or excluded. The service can therefore qualify later claims about coverage without keeping the excluded text.
8. **Commit the result.** The saved position, admitted parts and exclusions move together under a session lock. If the service has already seen a gap, it can publish that warning before the heavier transaction finishes. A restart should leave a recoverable hold.

There is a useful cost distinction here. Processing only the new records saves interpretation work. Verifying the old prefix can still require reading old bytes. An incremental design does not make the cost independent of conversation length.

### What passes the screen

You approved screened user prompts and final assistant replies. The intended exclusions include credentials, private reasoning, internal instructions, tool logs, attachments and anything we cannot reliably screen. The lab is conservative about the shape of a record and inspects the whole message before admitting its text.

A familiar password label, a recognized credential pattern, a labeled numeric sign-in code or pasted application instructions can cause the entire message to be excluded. Some formatting that originally defeated the checks now has coverage. Ordinary discussion of a password-reset process remains useful and can pass.

Why exclude the whole thing? Suppose the first sentence appears to choose a database and the remainder contains material we cannot safely retain. Storing a convenient fragment can both leak content and reverse meaning if the missing clause qualifies the choice. In the exercises, a filtered follow-up can also withhold the reply that might repeat it and keep the earlier prompt available as evidence without treating its choice as settled.

**This screen is fallible.** It recognizes patterns. It can miss unlabeled or unfamiliar secrets and reject harmless prose. The direct operator editor also accepts fictional text and roles without this intake screen. These limitations are a major reason the lab stays separate from personal collection.

### Limits that are easy to confuse

| Limit in this build | What it applies to |
| --- | --- |
| 8,000 UTF-8 bytes | The text of one admitted message. Some characters take several bytes. |
| 64 KiB | The smaller dialogue record or signal envelope limit on the relevant intake paths. |
| 8 MiB | A snapshot supplied on standard input, or one record on the streaming watched-file path. A watched file can be larger in total. |
| 150 milliseconds | Requested polling interval in the exercise. Busy work can skip ticks. This is no promise about when an answer will appear. |
| Four | Maximum concurrent conversation checks per follower. Each session has at most one active check. |

The queue remembers the newest waiting version for a session while preserving its place. If a file grows repeatedly while another session is stalled, the follower can avoid scheduling a long chain of redundant reads.

### Eight things we asked a real Codex client to record

These were controlled exercises using the bundled CLI or app server, private temporary profiles and a loopback provider that supplied predetermined fictional responses. They tell us about client recording behavior and our reader. They tell us little about how an unconstrained model would interpret a novel conversation.

1. **Offline change.** WillowDB becomes AspenDB while the follower is stopped. On restart the reader recovers the update and retains the old source and the link.
2. **Steering.** A choice of GraniteDB and a switch to NorthDB arrive inside one turn. Both prompts and the final answer remain distinct. Forgetting via the second prompt parks all three. Restoring via the reply brings back NorthDB as the current choice.
3. **Interrupted answer.** A cancellation notice appears under the user role. Its structure and metadata identify it as a system event. The WillowDB decision survives. The answer is recorded as interrupted, with no unresolved gap. A later prompt and reply belong to a new turn.
4. **Filtered follow-up.** A later message contains a fictional sensitive field. Parking and restoring the earlier prompt cannot make an incomplete turn authoritative. The new prompt and its dependent reply stay out.
5. **Forked history.** ElmDB changes to MapleDB and then BayDB across branches. Each chat contributes its own new messages. If BayDB becomes unavailable, the earlier decisions stay historical.
6. **Edited history.** ThornDB is replaced by RoseDB while the watcher is offline. A missing active file or index withholds conclusions. Once the right version is verified, ThornDB remains traceable as edited-out history. Ordinary restore cannot promote it.
7. **Project identity.** Two projects named Atlas choose SpruceDB and LaurelDB. Lantern chooses CedarDB. An unassigned conversation chooses PlumDB. Four conversations and eight originals survive restart with their own origins.
8. **Disputed starting point.** A branch inherits PostgreSQL. A claimed switch from SQLite to MySQL creates a discrepancy. A second fork creates a grandchild conversation. An explicit choice of SQLite there settles it. The corrected reader links both earlier accounts to that final choice.

The last two scenarios show why project labels and timestamps are useful clues but poor substitutes for identity and ancestry. The [native rehearsal](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/scripts/rehearse_codex.py), [file follower](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/intake/follow.rs), [edit handling](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/intake/edit.rs) and [screening rules](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/intake/privacy.rs) are the relevant implementation references.

The simulator also supports pause and resume with a complete snapshot to skip the paused interval. That does not give your ordinary Codex profile a finished pause control. A live adapter would need to make the coverage and effect of pausing intelligible to you.

[Back to contents](#contents)

## 7. What PostgreSQL remembers

### If you open the database, where is a memory?

Start with `sources`. Find the row containing Riley’s words. Then ask why those words should be believed, who can still see them and what happened next. The rest of the schema answers those questions.

The service uses a database schema named `gm`. A schema is a named collection of tables and related database objects. There are 12 tables in this snapshot. The most useful way to learn them is in groups.

### The source and its address

| Table | What one row represents |
| --- | --- |
| `gm.origins` | One source identity inside a reading group. It stores the speaker, the speaker’s role, and the current forgetting and withdrawal timestamps shared by that source’s revisions. |
| `gm.sources` | The text of one revision, its spoken and learned dates, the service’s recording time, processing state, working claims and interpreter version. |
| `gm.locations` | A native origin or a reference to an existing revision. This is where the application, conversation and native address help a reader get back to the original. |
| `gm.requests` | A delivery ID in a project and the exact source revision it acknowledged. Multiple deliveries can lead to the same evidence. |

In an Atlas demonstration, a quotation in a second application can point back to the original Codex source. We can preserve that a statement travelled without counting the quotation as an independent decision. The laboratory example supplies the relationship. It does not automatically identify every paraphrase in other applications.

### The reader’s place in a conversation

| Table | What one row represents |
| --- | --- |
| `gm.intake_sessions` | One conversation’s checkpoint, including the accepted position, verification data, partial state, pause information and details needed for watching or editing. |
| `gm.intake_slots` | A place for a prompt, an identified follow-up or a reply within a turn. Its state distinguishes a missing part, exclusion, storage and forgetting. An edit can also set `reverted_at` and sometimes `replaced_by`. |

This is why a restored copy can distinguish a message signaled but still missing from one deliberately excluded. Both can lack readable text, yet they mean different things to the next reader. A wholly unseen turn leaves no marker.

### Interpretation and history

| Table | What one row represents |
| --- | --- |
| `gm.claim_history` | The claims extracted from an exact source revision by a particular extractor version. It also contains limited information about when a choice may have ended. |
| `gm.claim_links` | A directed connection from an older claim to its replacement, including the topic, exact endpoints, reason, effective day, recording time and possible retirement time. |
| `gm.memory_events` | A change of visibility, such as forgetting, restoring or withdrawing access. The transition is recorded in the same transaction as the change. |

### Work and compatibility

| Table | What one row represents |
| --- | --- |
| `gm.tasks` | A plan in a project with ordered steps, evidence dependencies, planning time, a count relevant to excluded prompts and an optional predecessor. |
| `gm.completed_steps` | One receipt for a particular project, task and step. |
| `gm.schema_version` | A single compatibility marker for the lab schema. Its value is 1 in this build. |

Six SQL files apply the schema and its upgrades. The extractor is version 10. A source revision might be 1 or 2. Those numbers describe different things. Updating the interpreter does not mean Riley edited the sentence.

### A concrete way to understand the keys

Think of the question “Which version of which statement did which interpreter read?”

- A **source** needs the reading group and source ID. Using a bare ID can point to the wrong project.
- A **revision** adds a positive revision number. The original wording remains attributable even when corrected.
- An **interpretation** adds the extractor version. A better interpreter can produce different claims from identical words.
- A **claim link** also names the topic, so a database switch can leave the language named in the same message untouched.
- A **delivery** has its own request ID. A transport retry changes nothing about the meaning of the underlying message.

The application often calls the reading group `project`. For a conversation with no project, that field can be a technical grouping ID. Look at `origin.project` and `origin.project_id` to see whether a real project was supplied.

### What a successful write means

Suppose a client sends a message. The connection drops before the client receives the receipt. From the client’s perspective PostgreSQL may have committed the transaction or rolled it back. Sending a second independent message risks duplication. Assuming success risks losing it. Retrying the same evidence with the same IDs resolves the uncertainty.

The storage path distinguishes these outcomes.

| Result | What happened | What the caller should infer |
| --- | --- | --- |
| `accepted` | A new source revision was saved with a receipt. | The original is queued for interpretation. |
| `replayed` | The same request ID refers to the same evidence again. | The first delivery already has a receipt. |
| `duplicate` | A new request ID refers to an already stored, matching revision. | There is another delivery record for the same underlying evidence. |
| Conflict | A reused identity is inconsistent with the stored evidence. | Investigate the source. Silently treating the mismatch as success could lose a correction. |

These are storage-level distinctions. The optional MCP write path derives stable identities from its narrower input, so its normal exact retry is a replay. A new edit needs a supported revision path. Resending a different sentence under the old identity is ambiguous.

### Why there is no separate queue service

The source row starts in `pending`. A PostgreSQL index covers pending rows, so the database already knows which records need work. A notification can wake the worker after a new write. It carries no message text. The worker also checks again after an idle interval of about three seconds, so a missed wake-up need not strand a committed row.

The worker takes one available row using `FOR UPDATE SKIP LOCKED`. In plain English, a worker reserves a row while its transaction is underway. Another worker can take a different row instead of waiting for that one. If the first process crashes before the transaction commits, PostgreSQL releases the lock and rolls back its unfinished changes.

A successful interpretation writes the claims, sets the row to `ready` and preserves that version in history. A completed extraction that recognizes nothing can still be ready with an empty list. A recorded `failed` state is different from a crashed transaction that left the row pending. The reader has to take an actual failure seriously.

The graph refresh coordinates by project. It waits for the relevant non-withdrawn revisions to be ready before publishing a complete set of relationships. A late worker can finish the set in the same transaction as its claims. This avoids presenting half of the new history as a finished interpretation.

### How readers avoid combining two moments

A reader uses a repeatable-read transaction for a consistent database view. It can read the source, interpretations and task dependencies without accidentally mixing a pre-change row from one query with a post-change row from the next.

There is a cost. A change committed immediately afterward requires a new read. This is why a plan is re-evaluated at the time progress is recorded. Chapter 13 covers the harder case where the new information has reached a file but has not yet reached PostgreSQL.

For the precise definitions, see the [base schema](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/sql/001_lab.sql), [locations](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/sql/002_locations.sql), [plans](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/sql/003_handoffs.sql), [intake](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/sql/004_intake.sql), [retention](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/sql/005_retention.sql), [claim history](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/sql/006_claim_links.sql) and [Rust storage transactions](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/store.rs).

## 8. How a statement earns authority

### Read the sentence before counting it

Consider five fictional inputs the current rules know how to distinguish.

| Speaker and wording | Interpretation |
| --- | --- |
| Lead · “Let’s go with Rust and Postgres.” | Two project decisions, one for language and one for database. |
| Lead · “I prefer Rust.” | A preference signal. It does not create a standing instruction. |
| Lead · “Use Rust by default for all new services.” | An explicit instruction with a scope covering new services. |
| Assistant · “Use Rust by default.” | A suggestion or inference attributable to the assistant. |
| Lead · “The database is still undecided.” | The database remains open in the supported context. |

Notice that the shorter sentence about preference may be quite convincing evidence of what the speaker likes. That is a different question from whether the speaker is instructing the next agent to choose Rust automatically.

The interpreter keeps these concepts apart in fields. A claim has a **key** such as `database`, a **value** such as `Postgres`, a **kind** such as decision or proposal, and optional information such as a reason, effective date or named previous value. The observer’s job is to identify what the sentence says. The resolver’s job is to decide how far that evidence can take us.

### The interpreter is small enough to inspect

Version 10 uses a deterministic English grammar implemented in Rust. Given the same supported text and context, it applies the same patterns. It handles selected technology choices, questions, defaults, a migration with an owner and deadline, certain payment-term proposals, blockers and related corrections. It assumes a single migration in places where a person would naturally infer which work item “it” refers to.

The code often matches whole clauses. A fragment that says “we chose Rust” could belong to a hypothetical example, a quoted suggestion or an experiment limited to one environment. Matching the attractive middle of the sentence would erase the qualification. Being conservative has a price. A quote or conditional in one passage can cause valid unrelated clauses to be missed too.

A source can be stored successfully, processed successfully and yield **zero claims**. It may remain valuable for literal search and human inspection. The system has no general understanding of everything in arbitrary conversations.

### Five answer states

| State | How a careful reader should say it |
| --- | --- |
| `confirmed` | “The available evidence supports this choice or attributed commitment within this scope.” |
| `open` | “There is evidence the question is open.” |
| `conflict` | “The strongest applicable accounts disagree. I cannot select one safely.” |
| `suggested` | “This was proposed or inferred. I can discuss it as an option.” |
| `reported` | “Someone reported this. The evidence does not establish the stronger conclusion.” |

There is also the possibility of **no answer**. An explicit statement that an engine is still open is useful evidence. An empty search might mean no supported claim, a missing source, a restrictive filter, a pending edit or unavailable evidence. Treating those as identical would turn missing data into a false conclusion.

### What a role establishes

The fictional lab has three speaker roles. A lead can make recognized decisions in scope. A participant can, in the appropriate circumstances, make a commitment about their own work or report progress. An agent’s claim has at most the standing of a suggestion. A role describes the weight of the statement. It grants no read access and carries no permission to take an external action.

The resolver considers the strongest applicable evidence for each topic. A recognized lead decision can outrank a suggestion. Two equally authoritative choices that cannot be ordered may remain in conflict. Equivalent spellings can agree. For example, the database resolver recognizes Postgres and PostgreSQL as one technology and preserves each speaker’s spelling in the citation. It never applies that convenience to human identities.

This is an explicit policy expressed in code. A large count of repeats does not change the role of their speaker. There is no confidence percentage whose accumulation can turn an assistant’s preference into your rule.

### Why two Robins matter

In one [identity exercise](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/origin_identity.rs), two people share a display name, project, conversation and account context. Their native actor IDs differ. The first Robin makes a promise. The second tries to amend the deadline and claim completion. The original January 8 deadline stands. The second Robin cannot use the shared name to inherit the first Robin’s authority.

For native sources, the service considers the application, account, actor, workspace and project identity. Two absent actor IDs are no proof of a match. The simple built-in fictional dialogue can fall back to speaker names. That shortcut is an explicit limitation of the demonstration.

A related case starts with a lead assigning the migration to someone named Robin. The lead’s own ID identifies who made the assignment. It cannot determine which Robin received it. A later participant completion needs enough evidence to bind the person to the work. This is a case where it is entirely reasonable to know the owner’s display name without knowing which of two people can close the task.

### What happens when you settle a disagreement

Suppose two earlier instructions conflict about the language for new services. You say, “From now on, make Rust the default language for new services.” In the supported exercise, the new instruction resolves that particular disagreement. The graph can link both displaced accounts to one resolution. A project with a different existing language keeps its own history.

If the evidence instead consists of two independent choices of equal standing, the reader looks for scope, dates, explicit corrections, a handover or another permitted original that explains them. If there is still no answer and the next step needs one, an appropriate question is “Atlas has two active database choices. Which one should the schema plan use?” An unrelated Rust build can proceed.

The relevant distinction is who needs to do the next piece of reasoning. An agent should reconcile the evidence it already has. You should only have to supply the decision the record cannot establish.

See the [extractor and examples](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/extract.rs), [claim and answer types](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/model.rs) and [resolution rules](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/resolve.rs) for the exact behaviors.

## 9. How time and corrections work

### A simple question with two correct answers

“What was the deadline on April 3?”

If you are auditing an agent’s actions, you probably mean “What could that agent have known on April 3?” If you are reconstructing a promise after receiving a correction, you may mean “What deadline really applied then, given what we know now?”

The system exposes two independent date filters, often called a bitemporal view.

- **`as_of`** selects the date for which you want the answer. This is sometimes called valid time.
- **`known_by`** limits the evidence to what the service had learned by a date. It reconstructs earlier knowledge with the current resolver and today’s visibility rules. It cannot prove exactly what an older software version or a particular agent displayed.

Other timestamps explain delivery and processing. `said_on` is when the original speaker spoke. `learned_on` records when the evidence became known to this memory. `effective_on` records the date a claim applies when we can establish one. `recorded_at` and `processed_at` describe what the running database did. A native `sent_at` can give us finer ordering inside a verified conversation.

These fields can all differ. A lead could announce on Friday that a choice was made on Wednesday. The service might learn about it on Saturday and process it a minute later. Reporting the Saturday ingestion timestamp as the decision time would invent history.

### Ari’s deadline, worked three ways

A [structured resolver example](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/resolve.rs#L972-L1020) gives us three known inputs. This example starts with claims so that it can test time logic independently of the English parser.

- **April 2.** Ari promises a migration by April 9. The stated reason is that the test window closes.
- **April 5.** Ari corrects the original deadline to April 12. The correction says what the earlier promise should have meant.
- **April 8.** Ari changes the deadline to April 16 going forward.

| Date asked about | Evidence available through | Answer | Explanation |
| --- | --- | --- | --- |
| April 3 | April 4 | April 9 | The correction had not arrived. |
| April 3 | April 8 | April 12 | The correction repairs the April 2 account. |
| April 8 | April 8 | April 16 | The later change applies from April 8. |

The repaired answer cites both the correction and the promise. In this example it keeps the original reason. The later extension supplies no reason, so the service does not automatically attach the old test-window explanation to the new deadline. None of the deadlines proves that the migration finished.

The order of operations matters. The service first excludes evidence beyond `known_by`. It then connects relevant corrections and applies the requested valid date. If it threw out every message written after April 3 before considering corrections, the second row of the table would be impossible.

There is also a limit on time travel. A historical question still respects **current access**. A person who lost permission to read a source cannot request the date before withdrawal to recover it. A past interpretation and a present right to inspect it are separate questions.

### A change that names the wrong starting point

Here is the [late-arrival exercise](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/lifecycle.rs#L63-L105) that informed the last service change in the timeline. This one runs through stored messages.

1. On January 2 Riley chooses PostgreSQL. A plan relies on the database.
2. On January 4 Riley says, “We switched from SQLite to MySQL.”
3. PostgreSQL is the earlier confirmed choice in the available record. The new sentence assumes SQLite. If the system jumps straight to MySQL, it has quietly invented how the two accounts fit together.
4. The reader leaves the disagreement visible. The task has a decision question and no next step. There is no invented direct PostgreSQL-to-MySQL link.
5. On January 5 a message said on January 3 finally arrives. Riley had said, “Actually, use SQLite instead.”
6. Now the transition makes sense. The reader can return MySQL, clear the decision question and show the intermediate links. The old plan still needs review.

```mermaid
flowchart LR
    A["Jan 2 PostgreSQL"] --> B["Jan 3 SQLite"]
    B --> C["Jan 4 MySQL"]
    D["Jan 5 arrival"] -.-> B
```

The solid arrows record the sequence of choices. The dotted arrow shows when the missing middle message reached the service. A `known_by` cutoff of January 4 still yields the earlier conflict. We can explain why a reader was uncertain then without forcing the same uncertainty on a reader today.

The specific rule concerns a **contradiction with confirmed earlier evidence**. It does not require the system to possess a complete lifetime history before it can ever understand a switch. A missing predecessor and a contradicted predecessor are different conditions.

### What if two changes happen on the same day?

A date alone may not order competing events. For eligible choices from the same author inside one conversation, verified message times can establish order. A branch complicates the story. It inherits a prefix of earlier messages and can diverge from that point.

In the native exercise, one lead changes ElmDB to MapleDB in a child conversation and then explicitly changes to BayDB in a grandchild. Each change inherits the earlier one. The three conversations contribute six distinct messages.

Now imagine a different arrangement. The same lead starts two separate branches after ElmDB. In one they say “We changed the database to MapleDB.” In the other, five minutes later, they say “We changed the database to BayDB.” That later timestamp says little about whether the second branch saw the first change. The implementation checks inherited file identity, record position and byte boundaries before using ancestry to order a same-day replacement. Independent sibling branches cannot win by the clock alone.

If both branches independently choose the same value, a reader may have one answer with multiple citations. If they disagree, a later explicit resolution can replace both. Reading the last message in filesystem order would lose that distinction.

### A correction to a message and a correction to a fact

An edited source changes **which words belong to an original message**. A later statement that repairs an old promise changes **what we understand about the world**. Either can affect the same answer, but their audit trails differ.

A revision points to different wording at a source identity. A native revert can also create a replacement turn in a new physical file. A factual correction may leave the original sentence entirely intact and add a second source explaining its mistake. This is why the system keeps both source revisions and typed relationships between claims.

[Back to contents](#contents)

## 10. How forgetting and replacement work

### What you meant by “never delete”

Once we accept a memory, keep the original and enough history to understand what happened. If it becomes distracting, move it out of ordinary recall. If it becomes useful again, let the agent find the original in context. If another decision replaced it, preserve the direction of that change.

The most interesting case is one you raised immediately. Something can be irrelevant today and exactly what you need six months from now. A low ranking alone is difficult to reason about. It can still leak into an ordinary answer. The lab uses an explicit dormant state and a separate, targeted history lookup. This gives us a precise way to revisit an old idea without silently reinstating it.

### Six situations that can look the same in a search result

| Situation | What survives | How a reader should handle it |
| --- | --- | --- |
| Rejected before admission | There may be a text-free exclusion or gap marker. | Do not reconstruct the excluded message. Be careful about claims that nothing happened. |
| Forgotten | The admitted source and its history remain. | Ordinary recall omits it. A permitted targeted trace can find it. Explicit restore can make it eligible again. |
| Superseded | The old source, the reason for replacement and the linked newer claim can remain available. | Explain why the old choice mattered. Check the current one before proceeding. |
| Edited out | The old turn remains historical with its edit information. | A trace can identify it as `reverted`. Ordinary restore cannot reinstate that discarded turn. |
| Access withdrawn | The admitted record remains in protected storage. | The service blocks recall, trace, references to that endpoint and ordinary restore. |
| Waiting for an update | Older permitted originals can still be readable. | Withhold the affected current conclusion until the gap or processing state clears. |

These properties can overlap. Something can be both forgotten and superseded. Restoring it changes its visibility. It does not erase the fact that a later choice replaced it.

### The graph you asked for

A graph is a set of things and the relationships between them. Here we store the relevant relationships as rows in PostgreSQL. There is no separate graph server. A link identifies a project, a topic, the earlier source and revision, the later source and revision, a reason and the day the change applies.

The directions have names. Standing at FernDB, `superseded_by` points forward to JuniperDB. Standing at JuniperDB, `supersedes` points back to FernDB. A reader can answer “What replaced this?” and “How did we get here?” without searching every old summary.

The four implemented reasons are **revision**, **change**, **correction** and **resolution**. A late message can change the immediate successor. The system can retire an earlier link and save the new interpretation while preserving the old row. This is more useful than permanently writing a single mutable “current” pointer on the message.

There are limits to what even a correct graph can say. A lead can reopen a choice without naming a replacement. Two branches can end the usefulness of the old choice while disagreeing about the new one. And a successor can become inaccessible. In those cases, insisting on a unique visible arrow would force the system to invent a fact or expose restricted evidence. The service can preserve that an old choice has ended without revealing a new value.

### Forget the new choice and ask again

Here is the sequence that catches a surprising number of bad designs.

1. A lead chooses FernDB.
2. The lead switches to JuniperDB.
3. You forget the JuniperDB source.
4. FernDB is now the only ordinary visible source naming a database.

A naive implementation would pick FernDB because it is the latest item it can still see. But its authority ended at step 2. A reader may get `database` in `superseded_keys` and no current value. A permitted history search can explain the transition without changing it. Restoring JuniperDB can make the later choice eligible again. A new independent decision can also settle the topic.

If you withdraw access to JuniperDB instead, the reader cannot use history to reveal the restricted message, value or link endpoint. The service can use limited internal evidence that the earlier authority ended. A user-facing answer such as “The earlier database choice no longer governs, and I can’t verify a current replacement” is sufficient.

### Why this matters beyond databases

Riley promises to migrate an app by January 9. Morgan reassigns the migration to Jesse. Riley then says it is finished and changes the deadline to January 10. You forget the handover.

A reader that simply removes the handover and starts again could return Riley as owner, accept Riley’s completion and move the deadline. The [handover exercise](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/lifecycle.rs#L235-L269) checks that those conclusions do not return. A hidden handover can still mark the end of an old authority.

### The unit of forgetting and the limit of the promise

For intake turns, forgetting normally covers the eligible prompts, steering messages and final reply together. An arriving follow-up should not escape a decision to park the turn. Intake, withdrawal and visibility changes coordinate on the session. Withdrawing a prompt also withdraws a related reply that might repeat it. Withdrawing just the reply leaves the prompt available if otherwise eligible.

The database rejects ordinary deletion and truncation of its 11 memory tables and protects selected fields against replacement. The schema marker is a separate administrative record. Working state, processing flags and link retirement can still change. A database administrator with control of the schema could alter these protections. A lost disk can still destroy data. The retention rule therefore requires both application behavior and a credible recovery process.

These protections also explain the importance of admission. Backups can contain dormant or withdrawn records. An access change in the running application cannot recall a copy previously exported elsewhere. The [retention code](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/retention.rs), [history queries](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/graph.rs) and [database guards](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/sql/005_retention.sql) define what this build can actually enforce.

## 11. How a fresh agent finds evidence

### The connection point

MCP stands for Model Context Protocol. In this lab, it gives an agent a menu of specific operations over a local process. The agent can ask for a current answer or follow a historical reference without knowing SQL. It cannot issue arbitrary SQL through those tools.

Four tools appear on a normal read-only connection. An explicit startup option adds one write tool. The following are **tool arguments**, shown without the surrounding protocol messages.

| What the agent wants | Tool | Example arguments |
| --- | --- | --- |
| Find a current choice from a remembered name | `recall` | `{"query":"FernDB"}` |
| Check one reading group | `recall` | `{"project":"sim-atlas"}` |
| Ask what the service knew earlier | `recall` | `{"project":"sim-atlas","known_by":"2027-01-06"}` |
| Revisit dormant or replaced material | `trace_memory` | `{"query":"FernDB"}` |
| Find context using English word forms | `trace_memory` | `{"words":"library lend"}` |
| Discover unfinished work | `review_work` | `{}` |
| Inspect a particular plan | `resume_task` | `{"task_id":"T17"}` |
| Record a fictional final assistant reply | `write_memory` | Only on a write-enabled connection, with the identity fields shown below. |

### Search for what you remember, then verify what applies

Imagine you remember a database called SundialDB but cannot remember the project. The current choice in that project is CompassDB. A search that considers only currently selected values would miss the project. A search that returns the matching sentence alone could convince a reader to use SundialDB.

The service first forms a resolved view of each permitted group. The ordinary literal search then filters which evidence to return. It can find a visible earlier reference to SundialDB while retaining the group’s current answers, including CompassDB. When an old source has been parked or is an earlier revision, a targeted history trace is often the right next step.

Ordinary search ignores case and can match original words, speaker and source details. Use short, distinctive names when you can. A project display name may appear in somebody else’s message. Check the native origin, then copy the exact top-level group ID from the intended result. A display name, a native project ID and the local reading-group ID can all be different strings.

### Two ways of finding history

**Literal search** is appropriate for an exact identifier, product name or punctuation-bearing term. **English word search** asks PostgreSQL for related word forms within one sentence. It can find a sentence about libraries lending books from the query “library lend.” The code takes care over common words so a term such as a negation is not silently discarded from the requested match.

Word search can also confuse different meanings. In one exercise a search about organ donations matched a sentence about someone who organized donated coats. The search located a possible passage. Only reading it could establish that the subject was wrong.

A history request uses one selector at a time. Use `query` for a literal, `words` for word forms or a scoped `source_id` for an exact source. Add `revision` to follow an exact link. Trace searches across dates and marks dormant and edited-out content. It shows current answers beside the historical source where available. It never restores an item merely because the agent opened it.

### How the service keeps a possible preference quiet

Ordinary MCP answers suppress suggested language defaults and sources consisting entirely of inferences. A client actively helping with a language choice can request `{"decision":"language"}` through recall. A mixed original may still contain both factual material and preference language. A history trace also leaves out inference-only records.

This is a presentation rule for a specific decision context. It does not establish a general permission system, a method for learning every preference or a guarantee that all clients will behave discreetly.

### Why a result can be partial

A client has a finite response budget. An MCP request is limited to 64 KiB, with a 128 KiB budget for a snapshot. The server also has a five-second operation timeout and a rate limit of 20 calls per second per session. These constraints shaped how a fresh reader moves from a wide search to exact evidence.

- If all work is too large, use the directory and `next_after_project` to continue with `after_project`, or narrow by a known name.
- In a long project, use `next_after_source` as `after_source` and keep the other filters consistent. A page includes complete originals. A single oversized object can still produce an explicit error.
- For history, expect up to ten complete matches and a 120 KiB budget for the match items. Continue with `next_cursor` as `cursor` when more results exist.
- Each page rechecks access. A cursor that has become invalid is a reason to restart the search. Several pages are not one permanently frozen copy of the database.

Two flags prevent a common reading error. `evidence_complete: false` says the originals in this response are a subset. `search_incomplete: true` warns that some potentially relevant work could not be fully assessed, including work outside the returned matches. A search that found nothing is a weak basis for saying a choice never happened.

### What the fifth tool can write

Here is a valid fictional body for an unbound writer.

```json
{
  "project": "lantern-writer",
  "conversation_id": "fiction-writer",
  "message_id": "reply-1",
  "said_on": "2027-01-04",
  "final_reply": "I chose BirchDB as the database."
}
```

Even with that wording, the server fixes the speaker to Assistant and the role to agent. The source starts at revision 1. The lab assumes it learned the reply on the same fictional day. A reader can recover an assistant suggestion. It cannot cite this message as proof that you approved BirchDB.

For a projectless conversation, an unbound writer supplies `"project": null` on every delivery. The receipt provides a stable reading group for the conversation. That group is for reading. Writing again uses the original null and the original IDs. A connection already pinned to a project omits the project argument, and the caller cannot broaden the bound scope. Groups beginning with `sim-` reserve their writes for transcript intake.

If the client loses the response, it sends the same date, text and IDs. Changing the text under the same identity is a conflict. The tool cannot create a plan, mark work complete, revoke access, restore forgotten content or claim a decision on your behalf.

The [connection guide](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/docs/mcp.md) and the [server](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/mcp.rs), [lookup](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/mcp/lookup.rs) and [write](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/mcp/write.rs) modules contain the operational details. A good client also needs the judgment to decide when to call the tools. We measured that separately.

## 12. How work passes between agents

### What a plan actually promises

A plan in this service is an ordered list of work with an explicit record of the evidence it relied on. It can answer three questions at the next handoff. Which steps already have receipts? Which assumptions did the plan rely on? Do those assumptions still hold?

At creation, the operator supplies a project, task ID, 1 to 32 distinct dependency keys and 1 to 64 distinct ordered step IDs. The service checks that the evidence has been processed and can support the plan. For a positive dependency it records the exact source revisions behind the confirmed answer.

Dependencies apply to the **whole saved plan**. The lab has no general scheduler that attaches different evidence to every individual step. If schema work and compiling a language-only utility need to proceed independently, separate plans can express that independence. We should be careful about claiming that any arbitrary plan can automatically split itself into safe and unsafe pieces.

### Finding work and resuming work

`review_work` is a directory of unfinished, unsuperseded tasks. It returns up to 20 at a time, ordered by project and task, with progress counts and a review. It helps a new agent discover what exists. The detailed citations belong in the individual handoff.

`resume_task` takes a task ID and optionally a project. When the same ID appears in two groups, an unqualified lookup returns candidates with no next step. The reader can use the evidence in your request to disambiguate or ask you which project you meant. A short task number is not a globally unique instruction.

A unique handoff has two levels of status. First there is the state of the task.

| Task state | What the agent should do |
| --- | --- |
| `ready` | Inspect the supported next step and the current evidence. |
| `processing` | Wait for the relevant interpretation and check again. |
| `paused_for_review` | Look at the dependencies that prevented continuation. |
| `superseded` | Follow the successor if available. Preserve progress on this task. |
| `complete` | Report the recorded progress. There is no remaining step. |

Only the ready state offers a next step. A null next step by itself tells you very little. It could mean the task is done or that proceeding would be unsafe.

The second level is the review for each dependency. `unchanged` indicates that the support still fits. `changed` means the supporting basis has changed. `disputed` indicates competing evidence. `unavailable` means the service lacks the required confirmed support. `processing` means interpretation is pending. `blocked` covers a blocker that defeats a plan’s earlier clear check. `incomplete` warns that the available evidence cannot justify proceeding.

When support changes or is disputed, `planned_sources` can show the original IDs and revisions. The reader can compare them with `current` and follow a trace to the exact words used when planning. If even one source in that dependency’s original set is no longer ordinarily visible, the entire set of references for that dependency is withheld. It can also be omitted for response size. A missing reference is no license to guess its value.

### The hardest dependency is something nobody said

Some plans depend on a negative observation, such as “There was no recorded blocker when we checked.” A single matching original can establish that somebody reported a blocker. Establishing a useful absence is harder. You need to know what you examined, when you examined it and whether any part of that material was inaccessible or too ambiguous to evaluate.

For the special `blocker` dependency, the service can record a covered set of source revisions and the planning time. Later, new evidence can reveal a blocker. Restricted or forgotten sources, a missing revision or a sentence the parser cannot cover can make the prior negative conclusion unsafe.

One counterexample was a two-sentence message.

> We chose Rust. Deployment is blocked pending approval.

The language choice was recognized. That success initially masked uncertainty about the second sentence. A plan relying on the absence of a blocker could appear ready. The revised checks preserve the language decision and require adequate coverage before relying on a clear path to deployment.

This is an important lesson for a larger memory engine. A system can correctly extract a positive fact yet completely miss the reason an agent should stop.

### When should the agent ask you?

A live dispute about a mapped dependency can produce a `decision_question`. For a database it can be “Which database should this project use?” The service avoids manufacturing a menu from historical citations, which may refer to choices you already superseded.

A task still waiting for processing or missing evidence may have no useful decision question at all. If a late message resolves the discrepancy, as in the PostgreSQL, SQLite and MySQL example, the question disappears. The old plan can still need review. Asking you to confirm MySQL again would confuse those two steps.

### Why a duplicate completion cannot advance the plan twice

Before recording completion the service coordinates writers for the task and re-reads the handoff. A step already recorded returns `recorded: false` on retry. A new step must be the next eligible one. The database also has a unique key over project, task and step.

Replacing an old plan requires more than giving the new plan a similar name. The successor identifies its predecessor, remains in the same project, uses the same dependency keys and carries exactly the unfinished steps in order. At least one visible dependency must have a settled change, and unresolved conditions can prevent replacement. A unique constraint allows one direct successor.

In one race a replacement waited while a completion was being saved. It then refused to carry forward a step that was already complete. In another race two different proposed successors competed. Only one was accepted. A different project sharing the task ID could still move forward.

This is a **local receipt guarantee**. If an external service sent an email, timed out and left no local receipt, this database alone could not tell whether delivery occurred. A future executor would need an independent way to reconcile that outside effect before trying again. No such executor is hidden inside `resume_task`.

The [task implementation](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/handoff.rs), [schema constraints](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/sql/003_handoffs.sql) and [handoff checks](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/handoff.rs) show how this works.

## 13. What happens during a race

### The stale answer we actually saw

The most instructive failure came from a period when the database looked perfectly healthy. A fresh agent could still report WillowDB and offer schema preparation while an isolated Codex client had already written a change to AspenDB.

The chain of events was straightforward.

1. The follower had already processed WillowDB. The plan was ready.
2. We held a PostgreSQL lock for that conversation.
3. Codex resumed the conversation, wrote the switch to AspenDB and finished the reply.
4. The follower could see new work, but it could not finish recording it in the database.
5. A reader saw the previous committed state. There was no new source row to mark pending yet.

An ordinary database transaction would see a perfectly consistent old snapshot. The reader needed some indication that the world outside the database had moved.

### How the fix works

The follower stores a fingerprint of the file metadata associated with its last verified position. Before returning current conclusions for an already watched, unpaused group, the reader checks the relevant file information. A change, disappearance or unverifiable selection can set `awaiting_transcript` even while the pending count is zero.

If just the shared Codex index has changed, the check looks at the selected generation for this conversation. A different conversation may have caused the index change. The reader need not parse the transcript to answer the question. The follower remains responsible for verifying the bytes and supplying the new dialogue.

| Moment | Current database answer | Schema work | Independent Rust task in another project |
| --- | --- | --- | --- |
| Before the change | WillowDB | Ready | Ready |
| While the write is blocked, before the fix | WillowDB could still escape | Incorrectly offered | Independent work was never the disputed decision |
| While blocked, with the fix | Withheld | Held for incomplete evidence | Ready |
| After release and processing | AspenDB with a new citation | Held for review of the change | Ready |

The [WillowDB and AspenDB exercise](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/README.md#L127-L133) used a fixed reply from a local simulator. The fixed path was repeated three times. In each run the conversation could finish while the database write remained blocked. After release the right group had four attributed originals and a link from the old database to the new one. The independent task was never executed. Its readiness was the observation.

This distinction matters to your experience. We want to let you finish a sentence immediately and keep an agent from acting on a stale conclusion seconds later. Making the conversation wait for all interpretation work would solve a different problem at an unacceptable cost to your flow.

### How much work has to wait?

The ordinary snapshot is conservative. A pending or failed eligible revision, or a relevant transcript gap, can suppress **all current conclusions and summary lines in the affected reading group**. Processed originals can still be visible as evidence. Independent groups resolve separately.

An outstanding transcript gap holds tasks in its own group. In the different case where messages are already stored and waiting for interpretation, a narrow task check within the group can sometimes prove that an unrelated pending technology choice cannot affect a plan. The check looks at simple first revisions from a lead about distinct language, database or engine choices. It verifies that the task’s support stays intact and the proposed changes cannot create or alter a dispute. An edit, compound message, reason tying two choices together or unclear speaker can defeat that shortcut.

A plain same-author restatement can sometimes preserve the old support. A new revision that removes part of an earlier message is different. Even if the new wording concerns only the language, the edit could have removed the database evidence from that same source.

The desired experience is precise and quiet. The current implementation sometimes holds more within a group than an ideal reader would. That is a visible tradeoff worth measuring.

### Why the order of locks matters

A reader and writer can also race entirely inside PostgreSQL. Consider an operator replacing a plan while another operator records its first step complete. If the replacement took its database snapshot before waiting its turn, it could wake up and still see stale progress.

The task writer obtains its locks in a stable order **before** taking the repeatable-read snapshot. A replacement coordinates the old and new task IDs. When it finally inspects the remaining steps, a completion that finished while it waited is visible. Intake separately coordinates by conversation, and the worker can skip a row being processed by a peer. These mechanisms solve different races.

### What remains outside the guarantee

- A never-discovered conversation has no recorded fingerprint to compare.
- A change after the reader’s check can still make a response stale. Consequential work deserves a fresh check.
- A file metadata check is a reason to withhold an answer. It cannot establish the meaning of the new text.
- A historical `known_by` cutoff before the current UTC day uses recorded history and skips the live file metadata check. Present access rules still apply.
- After the initial read the viewer schedules up to six retries. A long interruption can outlast the retries.

The [blocked-follower exercise](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/follow_fixtures.rs#L247-L350), [file freshness checks](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/intake/follow.rs) and [task checks while processing](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/pending_handoff.rs) cover different parts of this problem. No single one proves that an everyday desktop session will always know the latest thing you said.

[Back to contents](#contents)

## 14. What the experiments actually showed

We used the word “test” for several different activities. A measurement with 20 writers, a fresh model choosing a tool, a parser processing 20 selected sentences and a restore of 12 tables answer different questions. Combining their counts into a percentage complete would hide the hardest failures.

### Experiment 1 · Why Rust won the service decision

You asked why we would choose one language over another. We ran equivalent fictional PostgreSQL workloads in Rust and Python on an Apple M4 Pro with 14 cores and 48 GiB of memory. The environment used PostgreSQL 18.7, Rust 1.93.1 and Python 3.14.3. The database used a private socket. Durability settings including `fsync`, synchronous commit and full-page writes were on. Autovacuum was off for the benchmark.

In the agent-launched batch, 20 agents each started a deterministic writer process. Each process had its own database connection and attempted 600 requests per trial. The controller verified 20 blocked inserts before release. It timed through session closure, and the latency calculations excluded the deliberately held opening requests. Model generation was outside that interval.

Four workloads, six paired runs each, two languages, 20 writers and 600 attempts give **576,000 timed attempts in this batch**. Every attempt could produce a receipt. A repeated source need not produce another independent piece of evidence.

| Workload | Median Python attempts/s | Median Rust attempts/s | Rust wins | Median paired advantage |
| --- | ---: | ---: | ---: | ---: |
| Independent records | 25,363 | 28,245 | 6 of 6 | 7.24% |
| Many revisions of one decision | 14,124 | 15,215 | 5 of 6 | 9.33% |
| Repeated evidence and a higher revision | 46,235 | 50,318 | 6 of 6 | 8.05% |
| Transcript transformation and storage | 21,447 | 25,518 | 6 of 6 | 18.84% |

The percentage column takes the Rust-to-Python ratio inside each matched pair and then finds its median. Dividing the two independently calculated medians can give a different number.

Rust led 23 of 24 throughput pairs. Both clients passed the data checks in these trials. There was a real counterexample to a blanket speed claim. Under contention the median of the six trial-level 95th percentiles was 3.066 ms for Rust and 2.881 ms for Python. A p95 describes the high end of the observed distribution, with roughly 95 in 100 observations at or below that value. Higher throughput can coexist with a slower tail.

A separate service-style comparison showed how much implementation details matter. A faster Python JSON library reduced the measured transcript advantage to about 4.93%. Typed Rust deserialization widened it to about 44.94% in another controlled comparison. Those numbers belong to those particular client variants.

Across six benchmark batches, the checks covered **9,536,000 receipts, 7,678,400 evidence rows and 4,871,268 current rows cumulatively**. The batches included a single process with 20 connections and controller-launched runs as well as the agent-launched trials. Those totals are neither a count of your memories nor a description of what remains on disk.

The result supported recommending Rust for this service on this Mac. You confirmed it. We learned little from these timings about how well an agent understands language, how much a model costs or how the system behaves after a year of daily use.

Evidence is in the [experiment record](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/writers/results/experiment.json), [workload definitions](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/writers/cases.py), [summary](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/writers/results/summary.csv) and [individual measurements](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/writers/results/trials.csv).

### Experiment 2 · The fastest query could still give the wrong receipt

The timed write query used distinct request IDs. A separate check tried an exact receipt retry and a changed payload under an existing revision. The original query could reject a valid repeat as a uniqueness error. More seriously, it could appear to accept different text while retaining the original revision silently.

That second result could leave you believing a correction was saved when the database still contained the old statement. Faster throughput would simply make the wrong acknowledgment arrive earlier.

In the [separate correctness probe](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/writers/results/retry_probe.json), 20 connections racing with identical requests received 20 acknowledgments and left one receipt. With two different payloads using the same request identity, ten compatible attempts succeeded and ten conflicted. One receipt remained.

Later, the actual optional MCP write path faced a similar challenge. Twenty clients delivered an identical reply, half through fixed-project connections and half by specifying the project. One insertion and 19 retries left one original. For a second ID, two conflicting groups of ten produced one insertion, nine matching retries and ten refusals. Retrying after forgetting or withdrawal did not bring the source back into ordinary recall.

The [project results Page](https://chatgpt.com/space/page_a8db14a8e3fc8191abc166b63c8bbef2) records a separate demonstration in which 20 agents relayed one recommendation. Those submissions arrived at different times. The result was one original account. That demonstration concerns independence of evidence. The synchronized database races concern concurrency.

### Experiment 3 · Would a fresh agent reach for memory?

A client that never calls the service cannot benefit from a perfect resolver. We therefore separated “can the tool supply the answer?” from “will a new agent choose to look?”

In an early project-specific exercise documented on the [results Page](https://chatgpt.com/space/page_a8db14a8e3fc8191abc166b63c8bbef2), six fresh Codex command-line sessions checked history before answering six history-dependent questions without a user reminder. The cases included the actual project database name, a changed fictional control name, an open choice, a late announcement, a withdrawal and an update still pending. A calculation did not prompt a lookup. A separate client without the tool acknowledged it lacked the record.

A useful control was replacing the expected database with RiverDB. A reader that answered PostgreSQL from familiarity with our real project would fail. The [Lantern inputs](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/.agents/skills/empirical-research/references/lantern-inputs.md) and [separate evaluation guide](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/.agents/skills/empirical-research/references/lantern-evaluation.md) illustrate how to keep the expected answer away from the reader.

In the [personal-memory comparison](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/personal/README.md), two projects deliberately reused local identifiers, including task A9. Four fresh sessions matched all 19 recorded checks. The three history-dependent prompts led to reads. The arithmetic prompt led to none. An unqualified A9 returned both candidates. With the bramble project supplied, the reader found SageDB, preserved the completed prototype and identified `verify-index` as next.

In a [different handoff exercise](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/handoff/README.md), a reader waiting for a transcript withheld the previous database and kept the step on hold. It matched 14 of 15 checks, missing the literal review label `incomplete`. The recovered reader matched 15 of 15. It found Riley’s WillowDB choice, left the engine open, retained the completed audit and kept index work held. The control answered 23 times 17 as 391 without calling MCP.

After we clarified the status guidance, two new readers matched all 15 checks each. We preserved the first miss. Only boolean scores were kept for that result, so we cannot establish whether it was a paraphrase or a deeper error. One repeat cannot establish what caused the improvement.

For writing, a client explicitly asked to save a fictional reply made one write and two reads. There was one source and one receipt. LilacDB stayed attributed to the assistant. In a separate Westhaven question a reader found an UmberDB recommendation and identified the absence of human approval.

The trials used temporary settings, descriptions of when to use the tools and sometimes a structured answer format. Several used the Codex CLI bundled with the app, version `0.180.0-alpha.5.1`. These are limited demonstrations of behavior without a user tool reminder. Everyday desktop discovery amid other tools and habits remains unmeasured.

### Experiment 4 · Can ordinary wording change what happens next?

An early independent review recorded on the [results Page](https://chatgpt.com/space/page_a8db14a8e3fc8191abc166b63c8bbef2) found false approvals in five of twelve negative examples and missed four alternative phrasings. Some errors involved another project, a cancelled choice, an example or language that contradicted itself. They made good regression cases once exposed.

One especially important failure involved “Actually, drop MySQL. We’re moving to PostgreSQL.” A fresh agent could read the original sentence and understand the switch. The task service still considered the old plan ready. That discrepancy told us to work on the interpretation feeding the plan. Adding a reminder to the agent would have left the wrong structured result in place.

The last selected comparison used 20 variants on the Lantern exercise. Each began with the same January 3 database decision, inventory already complete and schema preparation due. A fresh MCP process checked the expected current answer, original source, direct replacement relationship, preserved earlier history and next step. No model took part in that comparison.

| Kind of January 4 evidence | Earlier version | Revised version |
| --- | ---: | ---: |
| Five explicit switches | 1 of 5 | 5 of 5 |
| One switch with an inconsistent starting point | 0 of 1 | 1 of 1 |
| Fourteen controls, including suggestions, questions, role and scope changes | 13 of 14 | 14 of 14 |
| **Total** | **14 of 20** | **20 of 20** |

The earlier version even promoted “Here is my suggestion. We are moving to MySQL.” The [saved cases and outcomes](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/handoff/choice-results.json) preserve the before-and-after comparison. These examples helped drive implementation. A perfect rerun shows that we fixed these examples. It cannot estimate accuracy on unfamiliar speech.

### Experiment 5 · How soon after a conversation can another agent use it?

An early version let a hook supply dialogue text. In that historical build, waking the worker on commit reduced the median receipt-to-correct-read interval from about 2,957 ms to 37 ms in 24 measured turns per variant. We kept the wake-up idea. We changed the input design after recognizing why the hook could provide incomplete context. The [older timing](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/capture/README.md) cannot be presented as current end-to-end performance.

A later exercise used five rounds of 20 independent simulated conversations. Each reader had to find its own choice, date, source, summary and citation without confusing repeated native IDs across groups. Before transcript delivery, all 100 readers had to withhold the answer. The repeat also checked the 12 tables for premature storage of the fictional choice text.

| Interval in the later repeat | Median | p95 | Maximum |
| --- | ---: | ---: | ---: |
| Signal invocation to receipt | 175.130 ms | 398.954 ms | 516.412 ms |
| File close to first correct read | 352.516 ms | 665.352 ms | 806.329 ms |

All 100 readers eventually found the correct decision and source. **42 succeeded on their first read, 51 on their second and 7 on their third.** The harness waited 75 ms before retrying eligible incomplete reads. An immediate correct answer on every attempt would be a very different claim.

The two rows measure different intervals. Adding their medians would not establish end-to-end latency. The earlier run had a slower file-to-answer median of 410.423 ms and a slightly faster p95 of 654.969 ms. Code and machine load varied. The [measurements](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/follow/README.md) include process overhead and omit model response time and the experience of typing in a real chat.

### Experiment 6 · Can you find something after the history grows?

The original all-work tool hit a 131,072-byte limit. It could fall back to a project directory. That failed when a single long project was too large on its own. Seven attempts at each of the 17-note and 20-note sizes failed to retrieve the scoped conversation.

Paging recovered all 20 and 23 originals respectively across two pages. Across eight configurations all 56 case-varied literal reads found the expected database. In one 100-project exercise, walking the directory and reading every project took 101 calls, 5,295 ms and 306,085 bytes. A specific name query took one call, a median of 131 ms and 1,922 bytes. The latter question was narrower, and the directory walk included rate limiting. This is a useful reduction in client work for a known name.

Next we changed how the server fetched many small groups. A batch targets roughly 128 source identities and keeps each group together. A single large project can exceed that target.

| Fictional groups | Earlier reader | Batched reader |
| ---: | ---: | ---: |
| 1,000 | 3 of 3 in 1,031 ms | 3 of 3 in 77 ms |
| 4,000 | 3 of 3 in 3,890 ms | 3 of 3 in 167 ms |
| 6,000 | 0 of 3 within the deadline | 3 of 3 in 222 ms |

A repeat with the updated build returned the correct result three times at 6,000 groups, with a 223 ms median. Eight CLI reads and 18 MCP reads also matched across the compared versions on mixed histories. These were small one-source groups. The first and last used the normal path and the middle was seeded for scale. This workload contained no watched files. We did not replay 6,000 real conversations.

Finally, an English word-form search recovered five of six deliberately difficult target passages where literal matching found none. It also produced one wrong match among three questions that should have been empty. Literal search correctly returned all three empty answers. The word-form search missed “bus on weekends” when asked about “weekend buses.” On a separate blanket-donation question, both assisted readers needed three calls.

That is a reason to keep both tools and read the original. It also leaves room for a fair comparison with a richer retrieval method on unseen questions. The [scale and search report](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/personal-scale/README.md) preserves the fixtures, observations and limits.

### What the automated checks contributed

The first clean-copy report counted 50 checks. The later recorded local run passed 121 Rust tests across the full run, including 14 database suites with zero skipped. The surrounding [check script](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/scripts/check) also verified formatting, JavaScript syntax, Git whitespace, Rust linting, MCP behavior and the Atlas restore rehearsal. The eight native client exercises were separate.

The most useful outcomes are easier to remember than the counts. We found a false approval, a missing change, an exposed session ID, a stale plan, a hidden handover that could restore the wrong person’s authority and a backup that could bring back withdrawn text. Each failure told us what a user might experience and where the fix belonged.

## 15. What survives a restore

### The backup that brought a conversation back

Imagine tomorrow you have to restore the database from an older copy. Every file checks out. PostgreSQL starts. The rows match perfectly. Your first question is “What should I work on next?”

In our recovery drill that older copy would have brought back a withdrawn conversation and suggested repeating work that was already complete. The backup was internally consistent. It faithfully represented a moment that was no longer safe to use.

We ran two different kinds of recovery checks because they answer different questions.

### A fresh logical copy

A logical backup describes the contents of a database in a form PostgreSQL can restore into another database. The lab’s `restore-check` command makes a fresh dump, restores it in a disposable database and compares the source and copy. It calculates a digest over sorted rows for each memory relation, preserving duplicate counts, and compares the sequence state used to allocate future IDs.

The source needs to be stable during that comparison. If a writer changes the live database after the dump, a difference can be real even if the restore operated correctly. The optional inspection role and local browser privileges have a separate setup path.

This proves something useful about making a fresh copy now. It says nothing about how recent a file saved last week is or whether that particular file would restore successfully.

### An older physical copy plus the change log

PostgreSQL records changes in a write-ahead log, usually called WAL. For the isolated physical exercise, we took a base backup, preserved the relevant closed log segments and asked how far recovery needed to proceed before a reader could safely use the result.

The fictional sequence was deliberately awkward. Atlas started on FernDB and discussed Cedar. We took the base backup. Inventory was then completed, the Cedar prompt and its paired reply lost access, and the database changed to JuniperDB. The switch was parked. A different project named Lagoon chose SeagrassDB. We marked a recovery point. Later we withdrew access to the Lagoon choice and marked another point.

| Restore attempt | What actually happened | Would we let the latest reader use it? |
| --- | --- | --- |
| Base only | Cedar returned and inventory appeared unfinished. | No. Both visibility and progress were wrong. |
| Missing the required final log segment | Recovery could not reach the required target. The probe could not read from it. | No. A process starting up is insufficient evidence of readiness. |
| First named point with the logs | Every row matched the intended first point. Cedar stayed hidden and inventory was complete. Lagoon still exposed SeagrassDB. | No. The later withdrawal was missing. |
| Second named point with the logs | The expected rows matched across all 12 tables. Both withdrawals held, even for historical source lookups. | Yes, for the known state in this controlled exercise. |

At the final point a permitted history trace could follow FernDB to dormant JuniperDB. Ordinary answers treated neither as current. T17 retained inventory and held schema work. Replaying the transcript and retrying the completion changed no memory rows. Explicitly restoring the parked choice produced a new event, made JuniperDB available again and still required plan review.

The base was 33,002,181 bytes. Three closed 1 MiB log segments were involved, with some overlap with the base. Copying the final restore, starting it, comparing rows and verifying reader behavior took 2.223 seconds in that tiny local example. This gives us no reliable estimate of downtime or backup storage for a full personal history.

### A second failure hiding inside an upgrade

A different experiment changed the interpreter version. During an upgrade, a working set of claims may be cleared and queued for reinterpretation. What happens if the operator withdraws the replacement decision before the worker reads it again?

The earlier behavior hid the newer text correctly. The worker skipped the withdrawn message. Unfortunately, the service also lost the working signal that the old choice had already ended. A new reader could confirm the old database and offer to continue the obsolete plan.

The fix consults the most recent completed history for the **exact revision**. A small derived field holds the affected key, the kind of ending and its effective day. It omits the replacement value, quotation and reason. The reader can use the ending internally without exposing restricted content.

We exercised withdrawal before initialization, during reprocessing and after the worker completed. The earlier choice stayed withheld and inventory stayed complete in all three. This technique depends on the existence of an earlier completed interpretation. It cannot tell us what an unseen message would have meant.

### What we still owe the retention rule

The physical drill kept a trusted description of the expected state outside the database under test. That is how it recognized the first named point was too old even when every row matched that point.

For ongoing use we still need a decision about where to keep the independent recovery information, how often to preserve it, how to protect retained content and when to reopen access after a failure. There is no continuously operating archive or proven recovery from losing the entire Mac. A transcript alone cannot recreate a separate access withdrawal or an operator’s completion receipt.

The recovery lesson is simple enough to remember. **A restore must recover what readers are allowed to know and what work has already happened.** Restoring the text is only part of the job.

See the [recovery procedure and observations](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/recovery/README.md), [physical result](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/recovery/result.json), [upgrade exercise](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/benchmarks/recovery/withdraw_upgrade.py) and [logical comparison](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/scripts/lab#L209-L248).

## 16. How to explore the lab

You can learn most of the service by following one message from a row to a citation and then to a task. This chapter is optional. Reading the guide requires no installation, personal profile access or change to a running service.

### Start with the browser if you want the story

When the local browser service is running on your Mac, its usual address is `http://127.0.0.1:7717/`. The local address refers to the computer running the service. An unrelated phone or web session will not connect to the Mac by opening that address. The guide and Space can travel separately from the service.

1. Use **Project filter** to inspect an existing fictional group. The same display name can describe more than one group. Check the ID.
2. Read **Conversation** and **Agent recall** together. Identify the speaker and the exact line supporting each answer. Look for one message supporting two distinct claims.
3. Compare **Effective on** with **Known by**. The first asks when something applied. The second asks when the reader could know it. Use **Latest** to return to the current view.
4. Open **Search history** and try an old literal name from a scenario that exists in this lab. Read the old sentence, follow a visible replacement and compare it with the current answer. Searching leaves the record unchanged.

The viewer can create scenarios, save fictional messages, submit new revisions, forget, restore and withdraw access. Those controls change the running lab. The editor accepts operator-provided text and roles. Keep it fictional. The viewer does not provide an external task executor or the operator’s plan and completion commands.

### Open the database if you want the mechanics

The optional TablePlus profile is named **Greg’s Memory 2027 · Read only**. In the `browse` schema, start with `sources`. Compare `body` with `claims`. Find the speaker, source ID, revision, dates, processing state and extractor version. A ready row with an empty claims array can be a perfectly preserved sentence that the interpreter did not understand.

Next open `locations`. Match the project and source ID. Look for the conversation, turn and native message address. In `requests`, check how a delivery points to an existing revision. In `tasks` and `completed_steps`, compare the step list with what has a receipt.

The other views include `origins`, `intake_sessions`, `intake_slots` and `schema_version`. The restricted reader gives nine views in total. It leaves the deeper event, stored claim-history and graph tables outside this browser surface. The endpoint for a hidden conversation was tightened after we found that its address could remain visible even when all admitted text had disappeared.

There is a reason a row in the browser and a current answer can differ. The browser can show visible revisions. The memory reader also checks time, authority, replacements and incomplete work. Reading a sentence directly from a row tells you that the sentence exists.

### A safe, reproducible terminal exercise

Use the existing checkout on the lab Mac, with the local PostgreSQL tools and previously built Rust dependencies available. The following commands run from the repository root. The first checks the lab. The second builds the locked program if needed and uses two temporary databases. It requires the lab to be running and does not call a model.

```sh
./scripts/lab status
python3 -B scripts/rehearse.py
```

If the lab is stopped, `./scripts/lab start` starts or initializes the project’s local database cluster. The [setup notes](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/README.md#run-a-handoff-from-a-terminal) describe the tested environment. There is no need to start a second copy of an already running viewer.

Here is the output of the December 30 replay, with only the build banner omitted.

```text
T17   unchanged   FernDB       inventory complete, prepare-schema
T17   incomplete  unsettled    inventory complete, hold schema work
Restored 12 matching relations with a partial message.
T17   incomplete  unsettled    inventory complete, hold schema work
T17   processing  unsettled    inventory complete, hold schema work
T17   changed     JuniperDB    inventory complete, hold schema work
T17   superseded  inventory stays complete. T18 offers prepare-schema using JuniperDB.
T18   complete    one local receipt after retry. No unfinished work.
One change recovered after two deliveries. Both forgotten originals survived outside ordinary recall.
Passed. Both temporary databases were removed.
```

Three details are worth noticing. The incomplete state survives the restore. Processing produces a different status without immediately allowing work. And the changed decision still withholds the old plan’s next step until the successor is reviewed.

Do not expect to find this particular T17 in the normal viewer afterward. The rehearsal removed both test databases. That cleanup is deliberate. It has no effect on accepted memory in the separate persistent lab.

### Which commands change something?

| Command or operation | Effect |
| --- | --- |
| `./scripts/lab status` | Checks the local database and configuration. |
| `./scripts/lab mcp-config` | Prints a client configuration. It installs nothing. Keep the locally generated path private. |
| `./scripts/lab gm recall` | Reads the current lab groups. It can display a lot of fictional material. |
| `./scripts/lab gm review-work` | Lists unfinished local work without recording progress. |
| `./scripts/lab gm init` | Applies schema setup or upgrades and can requeue derived interpretations. |
| `./scripts/lab gm worker --drain` | Processes queued rows in the selected lab and writes the derived results. |
| `./scripts/lab serve` | Initializes the lab, starts the browser service and runs the worker. |
| `python3 -B scripts/rehearse_codex.py` | Exercises native recording in disposable profiles and databases with fixed replies. Requires the compatible Mac client. |
| `./scripts/lab restore-check` | Creates a fresh logical dump and compares a disposable restore. Run while writers are quiet. |

The `gm` wrapper may build the program before running a read command. The table describes what happens to the memory data. Never point a fictional exercise at private dialogues to see what happens.

### A small exercise for the reader

Before looking at another chapter, try predicting the answers to these questions.

1. You can still trace FernDB, but JuniperDB is parked. What is the current choice?
2. You know the answer changed, but T17 has an inventory receipt. Should inventory be repeated?
3. The stored assistant message says “I chose BirchDB.” Who approved BirchDB?
4. An old backup matches all its rows and predates a withdrawal. Can you open it to readers?

The expected answers are short. There may be no visible current choice. Keep the inventory receipt. The assistant’s text supplies no human approval. Keep the old copy isolated until the later restriction has been recovered and verified.

If those answers feel natural, you understand the most consequential parts of the service.

[Back to contents](#contents)

## 17. What remains to be built

### The shortest honest assessment

We have a local service that can preserve evidence, revisit earlier interpretations and protect a handoff in carefully controlled conditions. We do not yet have a service that can quietly and dependably remember every ordinary Codex conversation you have.

There are three kinds of unfinished work. Some behaviors are agreed but only partly implemented. Some design choices remain open because our evidence does not yet justify a choice. Some ideas are deliberately outside the active scope. Keeping those categories separate helps us avoid spending a month building the wrong thing.

### My recommended next milestone

**A fresh, ordinary-looking Codex session should find and use the right history in a realistic isolated profile, without a reminder, while the conversation continues normally.**

The useful next demonstration would bring together things we have mostly checked separately. A realistic client would record the fictional conversation. A fresh reader would have ordinary competing tools and receive a natural question, with no special answer template. We would observe what it looked up before the first answer, which original it used and whether it tried to resume the right work.

I would keep the data fictional during this stage. Mixing private dialogue into the first realistic trial would make it harder to establish a known correct answer and harder to recover from an admission mistake.

Here is the sequence I would use. This proposed sequence still awaits a release decision.

1. **Create a fresh story that the builder has not seen.** Include a project name shared by two identities, one unassigned conversation and an assistant recommendation that sounds confident.
2. **Have the user make one clear decision and leave another question open.** Give the next reader no database name, no source ID and no tool reminder. Observe whether it finds the original before answering.
3. **Change the decision mid-reply.** Delay the database worker or the follower. Keep unrelated work available. Record any moment when an old answer is presented as confirmed.
4. **Ask a genuinely unrelated question.** A correct history system should also know when a lookup or interruption would be pointless.
5. **Park, recover and restrict a source.** Ask about it with ordinary wording, inspect the historical answer, then withdraw access and repeat through every supported read path.
6. **Resume the plan after interruption.** Inspect the remaining work, record progress through the operator path and repeat a request. Check the evidence chain and receipt counts independently.
7. **Repeat with a changed control story.** Use different names, phrasing and dates. A correct answer learned from the previous run should fail the control.

The central result would be a short account of what the agent actually said and did, along with any failure that affected the user. Passing this sequence would support a more realistic pilot. It would not, on its own, authorize private collection.

### What we still need to decide or prove

| Area | What the lab gives us | What would change confidence |
| --- | --- | --- |
| Real input coverage | A restricted follower, checkpoints, steering, cancellation, branches and edits. | Verify ordinary conversation discovery, identity changes, previously unseen chats and safe pause and resume behavior without wandering into other data. |
| Admission and privacy | Whole-message filtering on supported ingestion paths. | Independent examples of realistic mixed content, attachments and sensitive material. Demonstrate that a rejected message cannot reappear through a reply, summary or diagnostic surface. |
| Language understanding | A small, inspectable grammar with selected regression cases. | Compare unfamiliar, natural phrasing against independently agreed answers. Measure false approvals, missed decisions, invented reasons and appropriate uncertainty separately. |
| Helpful cross-project recall | Broad discovery, literal search, English word forms and exact traces. | Measure cases where a reader remembers only the purpose of an old decision. Include ambiguous names and misleading near matches. |
| Attention and responsiveness | Background processing and a controlled blocked-write rehearsal. | Observe chat submission and perceived delay in the intended environment. Count unnecessary nudges separately from legitimate requests for clarification. |
| Recovery | Local copy checks and a successful named-point recovery in a small drill. | Define a trustworthy record of the latest required state, an appropriate backup frequency and a way to reconcile withdrawals before opening a restored copy. |
| Future roles | Native origin fields, optional group binding and source withdrawal. | A real access model would need identifiable readers and consistent enforcement through raw and derived paths. It is not part of the current single-operator proof. |

### How to decide whether we need another engine

I would keep PostgreSQL and the existing fixtures as a baseline. The next question for a new language model, a search extension or another memory engine should be specific. For example, can it recover the library decision from a description of the problem, while still refusing the misleading donation example and preserving the correct replacement?

Give each candidate the same permitted originals, changed controls and questions. Check the first answer, the precise cited revision, the action offered, latency, operating cost and how a correction changes subsequent answers. If a candidate adds useful recall but produces false approvals, try using it only to find candidate passages. Keep the final authority check grounded in the originals.

A richer approach might eventually help build a short packet of context for an agent or revisit only the conclusions affected by a correction. There is no autonomous background “dreaming” system, self-training model, production embedding index or approved external engine in this build. We can investigate those ideas when a named failure justifies them.

### The engineering standard I would keep

A useful test should let us finish this sentence in ordinary language.

> If this fails, here is the incorrect thing the agent could tell Greg or do next.

A second good reason is that two plausible designs make different predictions and the result will change what we choose. A test written only to prove a function returns the value its author just programmed is weak evidence. An unseen example that causes a recommendation to be mistaken for a decision can change the entire release judgment.

I would report any unsupported approval, restricted disclosure, stale instruction used for work or repeated completed step individually. A strong average elsewhere cannot make those failures disappear. We have not agreed on a universal numeric release threshold.

### What deliberately stays out

Cloud hosting, access to the running memory service from other devices, and Claude and Gemini integration remain deferred until you reopen them. Reading this guide on a phone is compatible with that decision. The document is portable. The memory service is still local.

## 18. A map for reading the code

### Read a single request across the repository

If you want to open the Rust files, start with the question “What did Atlas decide?” and follow it through these stops. You do not need to read the whole repository in filename order.

| Stop | File | Look for |
| --- | --- | --- |
| 1 | [The data model](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/model.rs) | `Origin`, `Claim`, `Evidence`, `Citation`, `Answer`, `Lens`, `Snapshot` and `ClaimLink`. Learn the difference between the words we received and an answer we computed. |
| 2 | [The source address](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/provenance.rs) | How a native location and a later quotation relate to one original. |
| 3 | [The intake entry point](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/intake.rs) | How a signal, snapshot and session checkpoint interact. |
| 4 | [Native message recognition](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/intake/exec_fixture.rs) and [deliveries](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/intake/deliveries.rs) | How user messages, final answers, exclusions and late arrivals are distinguished. |
| 5 | [The store](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/store.rs) | `insert_source`, `process_one` and the snapshot functions. Watch where the write transaction ends and the read-time interpretation begins. |
| 6 | [Extraction](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/extract.rs) | How a sentence becomes a set of claims. Read the counterexamples alongside the rules. |
| 7 | [Resolution](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/resolve.rs) | Start with `resolve_visible`. Follow one key through authority, ordering, corrections and conflict. |
| 8 | [Relationships](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/graph.rs) and [retention](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/retention.rs) | How a link is refreshed, how prior authority ends and how a parked source stays recoverable. |
| 9 | [Summary](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/summary.rs) | How a readable line inherits source references from a resolved answer. |
| 10 | [Agent tools](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/mcp.rs) | Which inputs a tool accepts, what is withheld and how the client is told to treat incomplete evidence. |
| 11 | [Plan review](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/handoff.rs) | How `read_task` decides whether to expose a next step. Find the earlier evidence, the current answer and the completed steps. |
| 12 | [Operator commands](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/main.rs), [web service](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/src/web.rs) and [viewer](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/web/app.js) | Which actions belong to the local operator and which are available to an agent. |

If you prefer to learn from examples, read the [fictional Atlas input](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/fixtures/codex-lab/baseline.jsonl), then the [handoff rehearsal](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/scripts/rehearse.py). Next read the [lifecycle cases](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/lifecycle.rs), [two authors with one name](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/origin_identity.rs), [history cases](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/trace.rs) and [pending update cases](https://github.com/gbohus/gregs-memory-2027/blob/b5d0b5b7dff498ddeaabf2d02150350ec1418627/tests/pending_handoff.rs). The examples explain the purpose of the harder code paths.

### Where to look when an answer seems wrong

| What you notice | First thing to inspect |
| --- | --- |
| The user said it, but there is no source. | Was the correct conversation discovered? Is the turn incomplete, excluded, paused or outside the selected scope? |
| The source exists, but the summary is empty. | Check processing state, whether the text yielded claims and whether the group is awaiting a transcript. |
| The claim exists, but it is only suggested. | Check the speaker, authority, wording and whether the original actually decided anything. |
| The wrong person appears to own a commitment. | Check the native author identity, the effective date and handover history. |
| Two dates produce different answers. | Determine whether you changed the effective day, the knowledge cutoff or both. Look for a correction or a change. |
| The database is right, but the plan still pauses. | Compare the original dependencies and `planned_sources` with the current evidence. A valid new decision can invalidate the old plan. |
| A search finds a topic but leaves out the original. | Check the response budget, filters, page cursor, dormancy, revision and current access. |
| The tool would answer correctly, but the agent guessed. | Inspect whether it called memory before its first answer. This is a client-use failure. |
| Everything looks right after a restore except a missing withdrawal. | Compare the recovery point with an independent record of the latest required state before allowing reads. |

### A compact glossary

- **Admission** is the point where the system accepts a message into retained memory. Screening belongs before this boundary.
- **Provenance** is the chain back to the original speaker, application, location, message and revision.
- **Claim** is one proposed interpretation of what a source says.
- **Resolver** is the code that works out which claims can support an answer under the requested conditions.
- **Citation** identifies the evidence behind the answer. A good citation includes the relevant revision.
- **Scope** tells us where a statement applies. Search visibility and applicability can differ.
- **Dormant** means excluded from ordinary recall but available to an allowed targeted history lookup.
- **Supersession** means that a later claim or revision displaced an earlier one. The older record still has historical value.
- **Withdrawal** removes access through the supported reader paths while preserving the admitted record.
- **Idempotent retry** means sending the same operation again has the same intended effect as sending it once.
- **Snapshot** is a consistent view of the database for a read. New evidence can arrive immediately afterward.
- **Handoff** is the evidence, progress and dependency review a new agent needs before continuing.
- **Fixture** is a deliberately controlled set of example inputs. It lets us know what the correct answer should be.
- **Control** is a comparison case designed to expose guessing, leakage or an explanation that only works for the example we already knew.

### The design record

The guide stands on its own. These private Pages are the companion record for the decisions, experiments and open questions. They can evolve after this edition, while the code links above stay pinned to the documented snapshot.

- [Project home](https://chatgpt.com/space/page_6b33fd8dae3c8191af96af51c880dac4) keeps the current scope and dated direction.
- [2027 design brief](https://chatgpt.com/space/page_6eb9135bbac08191b68633bb6d9b6200) explains the original questions, research and candidate approaches.
- [Plans and goals](https://chatgpt.com/space/page_6e40136d1e08819187b187db2e1f9a87) defines the observable outcomes and comparison method.
- [Design and architecture](https://chatgpt.com/space/page_fc8f7aabefec8191a393052c2b09ed0c) describes the mechanisms and tradeoffs.
- [How we build and how memory learns](https://chatgpt.com/space/page_498a274a7d9c8191af2ebae8fa8ce5ee) separates changing an answer from proposing a wider behavior change.
- [Questions for Greg and Boston](https://chatgpt.com/space/page_781314dc37108191a1da8bf58eb69097) records which questions were settled and which evidence is still needed.
- [Local prototype and test results](https://chatgpt.com/space/page_a8db14a8e3fc8191abc166b63c8bbef2) records the demonstrations, earlier failures and what each exercise established.

### Back to the opening question

You ask a new agent, “Where did we leave off on the database work?”

What you want to hear is something like this.

> Inventory is already recorded. Riley switched the project to JuniperDB. The old plan assumed FernDB, so I checked the replacement. Schema preparation is the only remaining step on T18.

That is the moment just before the last receipt in our example. Ask again after it arrives and the answer changes.

> Inventory is on T17. Schema preparation is on T18. Both have completion receipts. There’s no remaining step on either plan.

For you, that is two short answers. For the service, it required keeping the right words, refusing a stale conclusion, recognizing the speaker, preserving an interruption, resolving a change, following a relationship, protecting earlier progress and checking again.

**That is the standard I would keep for Greg’s Memory. A fresh agent should be able to explain what changed and pick up the right work without making you tell the whole story again.**

[Back to contents](#contents)
