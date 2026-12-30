---
name: design-principles
description: "Use for Greg’s Memory 2027 when choosing an architecture, reviewing a proposal, or changing capture, recall, correction, access or handoff behavior. Explain the tradeoff and what evidence would change the recommendation."
---

# Design principles

Start with the behavior at stake. Show what Greg should see in a fresh session and what could go wrong. Identify the relevant constraint, compare the simplest viable alternatives on that same case, and recommend one. Explain the cost and what would reverse the recommendation. Ask about a material unresolved choice when it affects the design.

## What is settled

Greg chose Model Context Protocol (MCP) for agent reads and writes on December 29, 2026. One personal memory spans all permitted work by default, including conversations without a project. Project filters are optional. Apply a choice only within its stated scope even when it is discovered elsewhere. Preserve app, account, workspace, project, conversation, author, message and revision when known for future reader roles. A speaker’s role describes their authority over a claim. It grants no read access. Connecting an agent does not activate capture.

When accounts disagree, check the permitted originals, scope, authority, timing and corrections. Keep independent work moving. If the evidence still cannot settle a decision, ask Greg one focused question when the affected work needs it. His explicit answer settles it once. Preserve both earlier accounts and their links to the resolution.

Greg chose Rust and PostgreSQL on December 29, 2026. Build for local Codex on Greg’s Mac. On that date Greg deferred Claude and Gemini integration, cloud hosting and cross-device access. Leave each deferred until Greg explicitly reopens it. He wants automatic capture across conversations, traceable back to the original app, workspace, project if one exists, conversation, speaker and source revision. Check for newer decisions. The engine, model, and live access remain open.

Greg approved screened user prompts and final assistant replies for the original dialogue layer on December 29, 2026. Exclude credentials, internal instructions, reasoning, tool logs, attachments and anything that cannot be screened reliably. A text-only notification may omit an attachment. Check the full message before saving its text or any derived memory. Exercise this with fictional input while live capture is off.

On December 29, 2026, Greg made retention a hard rule. Never delete an accepted memory. Forgetting lowers its relevance and can be reversed. A later question can uncover the original as history. Every superseded claim points to the newer claim or revision that replaced it. Keep the source, scope, effective date and when the change became known. A matching topic, replay or restoration of an older source cannot override a later decision. Removing read access blocks future lookups, including history. It leaves the record intact.

For a design review, use a handover as the counterexample. If the new owner is unavailable, the former owner cannot use their old assignment to confirm completion. An unrelated deadline can still stand. Keep the point when authority ended even when there is no visible replacement.

A clear decision establishes its own authority within scope without a second confirmation. Keep memory in the background. Mention inferred preferences only during a related choice. Repetition alone never establishes a standing instruction. Test corrections against original words, including the case where a summary gets the intent wrong.

## Apply the relevant principles

- **Use tests where they add value.** Protect a consequential user outcome, such as a correction being respected or a withdrawn source staying hidden. Base expectations on the decision or original evidence. Skip checks that simply restate what the code already does.

- **Distinguish evidence from inference.** Identify who said what, their authority, the project, date and source revision. Twenty agents repeating a recommendation still supply one original account. Keep a proposed rule provisional and scoped until Greg confirms it.
- **Keep history intelligible.** Separate when something became true from when the system learned it. A handover changes the owner going forward. A correction fixes a mistaken earlier account. Preserve the difference and flag equally authoritative conflicts.
- **Recheck affected work.** A plan can rely on a search that found no blockers. Retain the scope and time of that check. A new blocker should flag that plan for review. An inaccessible register leaves the answer uncertain.
- **Protect access at use time.** Check who can see the evidence now, including through derived summaries and historical answers. Finding a project choice in another project never makes it a personal default. Capture permission and permission to act are separate.
- **Keep conversation responsive.** Greg confirmed that a pending update should be mentioned only when it affects the requested answer or action. Keep independent work moving quietly. Withhold the outdated conclusion and recheck before relying on it. Check whether concurrent or late writes can expose an obsolete decision.
- **Keep knowledge useful across agents.** A promise to migrate by Friday supports questions about owner, deadline and reason. It cannot prove completion. Preserve enough evidence for new questions without requiring every business category in advance. Show how a fresh Codex session can resume on the same Mac after an interruption.

For a proposed mechanism, walk one example through capture, change and recall. Include cases the proposal leaves unresolved. Treat a new principle as a suggestion with a scope, supporting evidence and a counterexample to check. A design review alone authorizes no implementation or policy change.
