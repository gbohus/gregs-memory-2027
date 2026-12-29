---
name: empirical-research
description: "Use for Greg’s Memory 2027 to check a technical claim, compare candidates, design or run a controlled experiment, investigate a failure, or decide whether a proposed change has enough evidence."
---

# Empirical research

Turn the request into a falsifiable question tied to the relevant principle and user outcome. Explain what result would change the recommendation. A proposal to investigate something carries no approval to adopt it.

## Match the evidence to the question

Before adding a test, identify a plausible failure that matters to Greg or a decision the result could change. Derive the expected behavior from the goal or original evidence. Reuse an existing check when it already answers the question. Skip tests that mirror the implementation or only confirm work already done. Report the failure prevented, decision informed or uncertainty that remains. For a regression, use the smallest counterexample that exposed the bad behavior. For a comparison, choose the result that would change the recommendation before running it.

- For a capability claim, check the relevant version and primary documentation or owning code. Distinguish documented support, observed behavior in this environment and an inference about Greg’s workload.
- For a performance or quality claim, define the baseline, one change, expected answers and evaluation measures before looking at results. If asked for a plan, stop at the plan. If asked to run a comparison, run the feasible authorized checks and report any untested part.
- For a failure, reproduce the smallest case and locate the first wrong step. Separate missed capture, unfinished processing, skipped recall, bad retrieval, unsupported interpretation and incorrect continuation.

## Run a fair comparison

Use fictional evidence unless real material is specifically authorized for the test. Keep inputs, model, permissions, question wording and scoring constant. Change one variable at a time. Compare whole engines separately because they may change extraction, search and generation together.

For example, compare ordinary PostgreSQL search with the same search plus explicit links from decisions to dependent plans. Check whether the extra links identify work affected by a correction, and count unrelated plans flagged. PostgreSQL is the project decision. Any extension or engine remains a candidate until chosen.

For a decision or handoff test, use [Project Lantern inputs](references/lantern-inputs.md) and the separate [evaluator guide](references/lantern-evaluation.md). The coordinator may read both. Give the system under test only the relevant source messages. Keep expected answers, evaluator notes and this repository’s real decisions outside its context. Use fresh readers and a changed control case to catch answers based on prior knowledge.

When relevant, replay duplicates and late revisions. Run writers simultaneously before making a concurrency claim. A replay in a different order tests ordering only. Check revoked access in summaries as well as direct results.

## Report what the evidence supports

Record enough to reproduce the comparison, including input revisions, candidate versions, settings, counts, failures and the limits of the test. Compare quality, time, model cost and operational complexity where measured. Show a consequential miss even when the average improves. If no candidate was run, label the result a prediction or an experiment plan.

Recommend whether to keep the baseline, change it or gather specific missing evidence. A correction can become a regression case. Test inferred preferences against counterexamples before proposing any expansion of scope.
