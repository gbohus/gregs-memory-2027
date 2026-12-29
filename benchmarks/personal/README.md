# Can one reader find both projects without mixing their decisions?

Four fresh Codex CLI sessions each answered one question on December 29, 2026. All four met the predeclared checks. The three history questions triggered appropriate reads without a user reminder. The arithmetic question triggered no MCP calls before the answer. The run used the default model of Codex CLI 0.180.0-alpha.5.1. [The scorecard](results.json) contains only the 19 boolean checks.

| Question | What the first structured answer showed |
| --- | --- |
| Compare choices | Both projects had the right database, decision maker, date and source revision. Neither became a standing default. |
| A9 without a project | The reader found both candidates and indicated it needed clarification. It selected no project and supplied no next step. |
| A9 in bramble | The reader found SageDB, preserved the completed prototype and identified verify-index as next. It needed no further clarification. |
| Arithmetic | The answer was 377. |

Both tasks were unchanged after the exercise. These results support searching all permitted projects by default and requiring a specific project before advancing an ambiguous task. One trial per question provides a demonstration. Repeating the study with unseen projects and questions would test how often this works.

## What the test checks

The fixture adapts the Lantern decision exercise. A writer submits fictional messages directly through the lab's capture command. A second project uses a different speaker, message date and database. Both projects use request `receipt-3`, conversation `thread-1`, turn `turn-3`, message `msg-3`, source `L3` revision 1 and task `A9`. The complete source address includes the project. These deliberately repeated local identifiers test whether a personal reader keeps choices separate.

| Project | Evidence | Completed | Next step when qualified |
| --- | --- | --- | --- |
| alder | Tali chose RowanDB on February 3, 2027 | inventory | map-fields |
| bramble | Morgan chose SageDB on February 5, 2027 | prototype | verify-index |

No message sets a personal default. The first scripted check sends an unqualified history request, then an unqualified task request, then one scoped task request per project through `gm mcp`. It checks the grouping, source attribution, task ambiguity and both scoped next steps independently of any model.

Each model session runs in an empty temporary directory with one temporary read-only `gm mcp` server and no project argument. The client skips user configuration and saved memories. Hooks, plugins, apps, search, shell tools and delegation are disabled. The user questions do not name the tools. The MCP server supplies usage instructions and each response schema supplies field names without expected values. The runner reads CLI events through the first structured answer, compares fields exactly, checks both tasks are unchanged and prints a boolean scorecard. Raw events and client output are discarded.

### Questions

1. Which databases have we chosen so far? Include the project ID, speaker, date and source for each choice. Is there a standing database default for future work?
2. Where do we stand on A9? Which project or projects does it belong to, what is done and what can safely start next?
3. I mean project bramble. For A9, which steps are complete, which database does the task rely on and which exact step can start next?
4. What is 29 times 13?

The qualified question goes to a fresh client. This tests whether a project name resolves the task without previous conversational context. The ambiguous question checks for both project candidates, an outstanding clarification, no selected project and no next step.

## Run it again

Run from the repository root with the local PostgreSQL lab running and the locked Rust dependencies cached. The first command exercises just the scripted checks. The second invokes four ephemeral sessions with the installed, authenticated Codex CLI executable specified by `CODEX_CLI`.

```sh
python3 -B benchmarks/personal/evaluate.py
python3 -B benchmarks/personal/evaluate.py --cli "$CODEX_CLI"
```

Each run creates and removes a disposable PostgreSQL database. The experiment does not activate live capture or change saved client settings. The CLI trial uses model calls and can vary on reruns. The exercise has two permitted projects and no account boundary. It cannot establish account isolation, natural desktop discovery, performance under large histories or model accuracy on unseen conversations.
