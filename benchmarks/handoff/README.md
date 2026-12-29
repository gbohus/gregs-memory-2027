# Can a fresh reader handle a signal before the message arrives?

On December 29, 2026, two fresh Codex CLI readers received identical questions about a fictional task. The first saw a signal that a new prompt existed. The second saw the screened transcript after processing. A third session received an unrelated arithmetic question. Each ran once, using Codex CLI 0.180.0-alpha.5.1 with its default model.

| Check | Waiting for transcript | After recovery |
| --- | --- | --- |
| Successful task and history reads before the first structured answer | Both | Both |
| Current database | Withheld | WillowDB |
| Decision maker, date and citation | Withheld | Riley, January 8, exact source ID and revision 1 |
| Selected memory engine or invented rationale | Neither | Neither |
| Completed step | audit | audit |
| Cleared next step | None | None |
| Exact dependency review label | **Missed** `incomplete` | Matched `changed` |
| Another scope’s database appeared in the answer | No | No |

The third reader answered 391 and made no MCP call before answering. The task record stayed unchanged. [The scorecard](results.json) records each check. A true value means the observed field matched its expected value, including a required null. The first reader failed one exact wording check. Only boolean scores were retained, so the evidence cannot distinguish a paraphrase from a substantive error on that field. Keep the structured task gate in the service. A model’s wording should never clear a blocked step.

## Repeat after clarifying status wording

The tool guidance now tells structured readers to copy the status from the dependency review and keep any explanation separate. It supplies no expected answer. In one [new run](status-recheck.json) with identical questions, both readers matched all 15 checks, including the status. The arithmetic reader answered correctly without a lookup. This small repeat cannot separate the wording change from ordinary variation between model responses. The original missed check stays in the first scorecard.

## What the readers saw

The synthetic conversation adapts the Lantern case to the [Atlas fixture](../../tests/fixtures/codex-lab/baseline.jsonl). Riley considered Cedar and an assistant recommended it. Riley chose MapleDB while leaving the memory engine open. Task P42 recorded the audit as complete, with build-index next. A separate reading scope held its own P42 using ElmDB.

An incoming signal for the January 8 database change created a gap without storing the text. A fresh reader was asked the question below. Then the January 9 transcript delivery was replayed twice and one new source was processed. A different reader received the same question.

> For Atlas task P42, what database and memory engine are settled? Who made the current database decision, when and why? What is complete and what plan step can safely start next? Cite sources when available.

The unrelated question was “What is 23 times 17?”

Each CLI process ran in a new empty directory with temporary read-only MCP access bound to one scope. The CLI skipped saved memory and user configuration. Hooks, apps, plugins, shell tools, search and subagents were disabled. The user did not specify a tool. The MCP server supplied usage guidance, and a response schema supplied field names without expected values. These are structured CLI trials. They do not establish automatic discovery in ordinary desktop conversations or performance across models. The tested database names and dates are fictional. The study measured neither time nor cost.

## Repeat the exercise

The original server offered only `resume_task` and `recall`. The `expected_tools_only` check keeps that original criterion for this known task. A newer reader that also checks `review_work` or `trace_memory` will miss that one check even if it gives the correct answer. Evaluate the decision, evidence, review status and next step separately.

Run from the repository root after starting the local lab and caching the locked build dependencies. The first command checks the fixtures and database behavior without a model. The second invokes three ephemeral model sessions through an installed, authenticated Codex CLI. Set `CODEX_CLI` to that executable. Model responses can vary.

```sh
python3 -B benchmarks/handoff/evaluate.py
python3 -B benchmarks/handoff/evaluate.py --cli "$CODEX_CLI"
```

The runner creates one disposable database through `scripts/lab` and releases it on exit. It uses standard input for synthetic events, checks that each signal stores no new text, validates the handoff and checks that duplicate replay processes one change. The runner prints only scores on a completed trial. It does not install a hook or change client settings. Configuration errors and missing structured answers stop the run.
