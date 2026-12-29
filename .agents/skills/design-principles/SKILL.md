---
name: design-principles
description: "Use for Greg’s Memory 2027 when choosing an architecture, reviewing a proposal, or changing capture, recall, correction, access or handoff behavior. Explain the tradeoff and what evidence would change the recommendation."
---

# Design principles

Start with the behavior at stake. Show what Greg should see in a fresh session and what could go wrong. Identify the relevant constraint, compare the simplest viable alternatives on that same case, and recommend one. Explain the cost and what would reverse the recommendation. Ask about a material unresolved choice when it affects the design.

## What is settled

Greg chose PostgreSQL for this project on December 29, 2026. He wants a portable service hosted in the cloud that continues working with his computer offline. His interest in GBrain, Hindsight and Flywheel left the engine open. Check for a later explicit decision before relying on this starting point. Do not infer a hosting provider, extension, implementation language or rationale from the database choice.

## Apply the relevant principles

- **Distinguish evidence from inference.** Identify who said what, their authority, the project, date and source revision. Twenty agents repeating a recommendation still supply one original account. Keep a proposed rule provisional and scoped until Greg confirms it.
- **Keep history intelligible.** Separate when something became true from when the system learned it. A handover changes the owner going forward. A correction fixes a mistaken earlier account. Preserve the difference and flag equally authoritative conflicts.
- **Recheck affected work.** A plan can rely on a search that found no blockers. Retain the scope and time of that check. A new blocker should flag that plan for review. An inaccessible register leaves the answer uncertain.
- **Protect access at use time.** Check who can see the evidence now, including through derived summaries and historical answers. Keep a project decision within its own project. Capture permission and permission to act are separate.
- **Keep conversation responsive.** Let Greg continue chatting during processing. Explain what a reader sees while a revision is pending and how duplicate, concurrent or late writes affect the answer.
- **Keep knowledge useful across agents.** A promise to migrate by Friday supports questions about owner, deadline and reason. It cannot prove completion. Preserve enough evidence for new questions without requiring every business category in advance. Show how a second client can resume without access to the first computer.

For a proposed mechanism, walk one example through capture, change and recall. Include cases the proposal leaves unresolved. Treat a new principle as a suggestion with a scope, supporting evidence and a counterexample to check. A design review alone authorizes no implementation or policy change.
