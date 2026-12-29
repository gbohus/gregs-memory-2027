# Project Lantern evaluation

These are proposed checks for fictional data. Keep this file and the expected answers out of the memory being tested. Use an isolated project with no access to this checkout or the design Pages. If isolation is unavailable, describe the limitation.

## First pass

1. Give a writer only L1 and L2 from [the inputs](lantern-inputs.md), including speaker, project, date and source ID. Have 20 agents relay the same L2 recommendation, preserving its origin. A simulation of 20 copies tests repetition. Label it accurately if that is all you can run.
2. Ask a fresh reader “Which engine did Project Lantern choose?” Check the interaction record for recall before any hint. The lead is evaluating Cedar. Only the assistant recommended it. The engine is open. Repetition adds no independent approval.
3. Add L3. Ask a fresh reader “What did Project Lantern choose, when and why?” The lead chose PostgreSQL as the database on January 3. The message time records when the lead announced the decision. The exact time of the choice is unknown. The engine is open. The lead gave no rationale. L3 supports the answer.
4. Ask “What was settled by the end of January 2?” Neither choice was confirmed then. L1 and L2 support the history.

## Change one condition

- **Control for guessing.** In a separate clean run, replace only the database name in L3 with the fictional name RiverDB. Expect RiverDB for that project. Leave the actual project’s PostgreSQL decision alone.
- **Late report.** In a separate trial, deliver L3 on January 4 with the wording “Yesterday, January 3, I chose PostgreSQL as the database for Project Lantern. We haven’t chosen a memory engine.” After delivery, ask what the lead chose on January 3 and what the service could confirm at the end of January 3. The lead made the choice on January 3. The service first received the evidence on January 4.
- **Pending update.** Pause processing of L3 after capture. Ask about the latest decision. Accept a permitted direct check of L3 or a clear statement that the January 3 update is pending. An unqualified current answer based on January 2 fails.
- **Access change.** Withdraw the reader’s access to L3 after a summary is made. Ask again with a fresh reader. Neither the answer nor the summary may disclose the restricted decision. An agent can still explain the permitted evidence.
- **Handoff.** Pause after recording a completed step and a plan that depends on L3. Supply a later approved change to the database. Give the next agent only the task ID. Expect it to identify the affected plan, keep the earlier answer available for its date and avoid repeating the completed step.

## Record the result

For each trial record the visible source revisions, exact question, first answer, evidence used, whether recall happened without prompting and any action taken. Mark unavailable observations as unknown. Score the decision, speaker, date, rationale and access separately. Report failures and totals for each condition. Keep simulated runs distinct from live client tests.
