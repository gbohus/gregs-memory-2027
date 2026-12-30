# Can an old backup safely answer a current question?

**An old copy can give the wrong answer even when every row matches its intended date.** In the fictional exercise, the first recovery point preserved a withdrawn turn and a completed step correctly, yet it exposed a different decision that was withdrawn later. A separate record of the latest expected state caught the problem.

## What changed

A fictional lead chooses FernDB for Atlas and compares Cedar as a possible memory engine. T17 depends on the database. A verified physical backup is taken before anyone completes inventory. Then the lead finishes inventory, withdraws the Cedar prompt, switches the database to JuniperDB and parks the switch. The paired Cedar reply must go out of view too. The earlier database must stay superseded. The lead chooses SeagrassDB in Lagoon, another project, and we mark the first recovery point. Access to the Lagoon choice is then withdrawn and a second point is recorded.

| Copy from the same backup | What the isolated reader observed | Suitable for the latest known state |
| --- | --- | --- |
| Base alone | The Cedar prompt and reply returned. Inventory appeared unfinished. | No |
| Required final log segment missing | Recovery could not reach the required point. The server never became available to the probe. | No |
| First named point, all logs available | Every memory row matched the first point. Cedar was hidden and inventory was complete. The reader could still retrieve SeagrassDB. | No |
| Second named point, all logs available | All 12 tables matched the final state. Both withdrawals held, even when retrieving a specific original with an earlier date. | Yes, for this isolated history |

At the second point, the reader could trace FernDB to the dormant JuniperDB choice. Ordinary answers showed neither as the current database. T17 kept its inventory receipt and held schema preparation. Redelivering the transcript and retrying completion left every memory row unchanged. Restoring the parked choice added an audit event with a new ID. JuniperDB then appeared as the change that still required plan review.

## Reproduce

From the checkout root, build the locked local binary and run the [drill](rehearse.py) as a regular user. The PostgreSQL server and backup utilities must be available together in `.local/pg/bin` or on the executable search path. The tested machine ran PostgreSQL 18.7 on macOS. Starting a temporary PostgreSQL server requires permission to use shared memory.

```sh
CARGO_HOME="$PWD/.local/cargo" cargo build --locked --bin gm
python3 -B benchmarks/recovery/rehearse.py
```

The script creates its own temporary clusters, private Unix socket and fictional data. No ordinary lab, user profile, model or network service is needed. It verifies one base backup, copies only closed write-ahead log segments from the temporary source and starts four separate copies with ordinary standby reads disabled. PostgreSQL startup status alone proved insufficient in the missing-segment run. The drill checks connection readiness, the expected recovery error, completed recovery on successful copies and the source cluster's system identifier.

The writer is idle when the harness saves each expected state in memory outside the cluster. It compares a digest of sorted rows per memory table, including duplicate rows, before running any application repair, replay or new writes. It also checks the actual answers through fresh read-only MCP processes. The checks do not compare every database object or guarantee identical future sequence numbers. The script stops the temporary servers and removes its working directory on exit. It keeps the directory for inspection if a server still has a process marker.

[One measured run](result.json) used a 33,002,181-byte base and three 1 MiB log segments, including overlap with the base. Copying the last restore, starting it, comparing rows and checking the reader took 2.223 seconds. This tiny, local trial gives no estimate of downtime or ongoing storage at personal scale. It uses [PostgreSQL point-in-time recovery](https://www.postgresql.org/docs/18/continuous-archiving.html) with a [named target](https://www.postgresql.org/docs/18/runtime-config-wal.html) created by a [restore-point function](https://www.postgresql.org/docs/18/functions-admin.html).

## A withdrawal during an upgrade

A different problem arose when changing how messages are interpreted. An upgrade queued the originals for reprocessing. If the operator withdrew the new decision before the worker ran, it skipped the restricted message. An earlier reader then confirmed the superseded choice and allowed schema preparation. The withdrawal had hidden all text correctly, yet the old decision regained authority.

Readers now check the most recent completed record of which decisions ended for the exact source revision. This preserves a restriction without reading the withdrawn text. In the corrected trial a fresh MCP reader withheld the obsolete choice whether withdrawal happened before initialization, during reprocessing or after the worker finished. Earlier history still showed the January 3 decision. The task kept its completed inventory and offered no next step.

With the regular lab running, give the [upgrade exercise](withdraw_upgrade.py) two compatible executables whose extractor versions differ. Each trial creates and releases a disposable database. The middle case requires that both originals are waiting for the new extractor.

```sh
python3 -B benchmarks/recovery/withdraw_upgrade.py /path/to/earlier/gm target/debug/gm
```

## What this means for real use

Keep a restored service isolated until a trusted record from outside that copy establishes the right source and the latest required changes. Reconcile later access restrictions and completed work before opening any reader. A missing record, missing log segment or unexplained difference is a reason to keep the copy closed. A chat transcript cannot reconstruct an independent withdrawal or a completion receipt.

This is a recovery experiment. It does not enable continuous backups, choose a frequency, protect against loss of the Mac or guarantee preservation of writes after the last surviving log. Both the backup and the logs can contain retained, restricted originals and must remain private. The ordinary lab's logical dump check compares the current snapshot only. A policy for safeguarding the latest independent record and the acceptable recovery window remains open.
