# Agent writes with the user's approval (0.4.0)

Status: design, nothing implemented. Base: `99c3799`.

An agent proposes SQL. DB Craft shows it, and runs it only after the user approves it there. The
decisions that belong to the user are in [section 11](#11-decisions-for-the-user).

## 1. The idea in five rules

1. `dbcraft-mcp` never writes to a user's database, as now. It only delivers proposals, and
   `tests/no_way_to_write.rs` keeps enforcing it.
2. The application runs the change, from the copy it has in memory and showed on screen.
3. **An approval is a click inside the application. It is never read from disk or from a message**,
   so there is nothing to forge and no tool that approves.
4. Every doubt ends in "not run". The only exception is a lost `COMMIT`, which ends in "unknown".
5. `prod` never gets as far as a proposal.

## 2. Permission

`AgentAccess` gains `Write` («Escritura»), above `Read`. It is stored as `level = 'write'`.

- 0.3.0 can only have stored `none`, `schema` or `read`, so an upgrade cannot create a write grant.
  Nothing is converted.
- Unknown text means no access, as now. For 0.3.0, `write` is unknown text, so going back to it means
  *less* access (its test `an_unknown_level_means_no_access` already covers this value).
- `effective()` never returns `Write` in production. There, `Write` counts as an unconfirmed `Read`,
  which is «Solo esquema». No confirmation can raise it.
- `Write` is lowered to `read` on disk when the engine, host, port, database, URL, user, TLS, SSH or
  environment of the connection changes. It is a trigger, so it also works if 0.3.0 makes the change.
  Leaving production does not bring the permission back. The new trigger needs a new name:
  `CREATE TRIGGER IF NOT EXISTS` does not replace the ones 0.3.0 created.
- It cannot be turned on for a connection that is read-only, in memory, in production, or without an
  environment (decision B). Turning it on asks first, starting at «Cancelar».
- The general switch still wins over everything.

## 3. How the two processes talk

| Option | For | Against |
|---|---|---|
| **A. Table in the local database, sealed (chosen)** | Already shared, transactional and tested on the three systems. No port. An atomic claim is one `UPDATE` | Something is on disk, so it has to be encrypted. The application has to poll |
| B. Named pipe / Unix socket | Nothing on disk, immediate | Two implementations. The default ACL of a Windows pipe is too open and fixing it needs unsafe code. Socket paths are limited to about 104 bytes on macOS. Two windows compete for the name, and another program can take it first |
| C. TCP on localhost with a token | Same code everywhere | An open port, reachable by other users of the computer |
| D. Files in a folder | Simple | A, without transactions |
| E. MCP elicitation | Standard | The client answers it, and that is not the user's approval |

**Presence.** One window at a time is the *approver*. It holds `<db>-approver.lock` with
`File::try_lock`, as connections already do. The system releases it however the program ends. The
server tests it with `try_lock_shared`, so several servers do not disturb each other. If the approver
closes, another window takes over at its next poll.

**Sealing.** SQL may contain passwords, and DB Craft never keeps those readable on disk: the consoles
are encrypted for the same reason. The permissions of the data folder do not cover backups or copies.
So:

- On becoming the approver, the window creates an X25519 key pair and a session id. It publishes only
  the public key and the id. The private key never leaves its memory.
- The server seals the proposal with X25519, HKDF-SHA256 and AES-256-GCM (all in `aws-lc-rs`, already a
  dependency), and authenticates the proposal and session ids. Inside goes a random key for the answer.
- Closing the application makes every proposal on disk unreadable for good. The vault is not used, so
  it asks nothing. An answer invented by editing the database does not open, and the server says
  «unknown» instead of believing it.

**Table `agent_proposals`.** In clear: id, approver session, state, creation and expiry times. Sealed:
connection, SQL, client, reason and answer. States:

```text
pending ─┬─ claimed by the approver ─ running ─┬─ done
         ├─ rejected                           ├─ failed   (all undone)
         ├─ expired                            └─ unknown
         ├─ void        (connection or permission changed, or the application closed)
         └─ withdrawn   (the client cancelled or left)
```

Each arrow is `UPDATE … WHERE id = ? AND state = ?` and must change exactly one row. That settles
withdrawing against approving.

**Polling.** Only while some connection has `Write`: `PRAGMA data_version` once a second, on the
agents thread, without repainting unless something is new. With no write permission there is no thread
and no lock.

**With DB Craft closed** the server refuses at once and stores nothing: «Abre DB Craft para poder
aprobar cambios». It never starts the application. On becoming the approver, a window voids what was
pending. If the application dies while running, the server sees `running` with the lock free, reads
once more, and answers `unknown`.

### What another program of the same user could do

The operating system does not separate programs of the same user, and **many agents can also run
commands**. Such a program could:

- read the vault or the connection data and connect to the database by itself, with no DB Craft;
- grant itself permissions in the local database, or point a connection somewhere else;
- insert proposals under any client name, delete them, or replace the public key to read later ones;
- **move the mouse and press «Aprobar»**, read the memory of DB Craft, or replace its executable.

It could not turn a row on disk into an execution: a person, or something acting as one, must press the
button on SQL that is on screen. So approval protects from what an agent does *through MCP*, from its
mistakes and from injected instructions. It does not protect from malicious software. The
documentation must say so, and keep recommending a database user with only the needed permissions.

## 4. The tools

- `propose_write(connection, sql, max_rows, reason?)`: validates, delivers, waits up to 25 s and
  returns the answer, or `pending` with an id. Clients usually give up after 60 s.
- `check_write(proposal)`: waits up to 25 s for the answer. It only knows the proposals of its own
  process, so an agent cannot look at those of another.

They are always listed, like the others, and marked `readOnlyHint: false`, `destructiveHint: true`,
`idempotentHint: false`. The six tools of 0.3.0 do not change. The instructions of the server, which
say «Todo es de solo lectura», do.

Cancelling the call, or closing the client, withdraws a pending proposal. Once running, only the user
can stop it.

| Status | What it says |
|---|---|
| `pending` | Waiting for the user. Use `check_write`; do not propose it again |
| `done` | Approved and saved, with the rows affected by each statement |
| `rejected` | The user said no. Do not insist or rephrase it |
| `expired`, `void`, `withdrawn` | Not run. `void` says that something changed, never what |
| `failed` | Approved, but failed at statement N and **all** was undone. The message of the engine, with secrets masked as now |
| `unknown` | It may be saved or not. Do not repeat it: ask the user to look |
| `not_allowed` | No write permission, too many proposals, or DB Craft is closed |
| `blocked` | Production, or SQL not admitted here. Includes the script, unchanged, to give to the user |

`RETURNING` rows are read to the end but not returned: only their number. The agent has
`run_read_query` for that. For a production connection the agent can see, the answer is always
`blocked` with the script. Nothing is stored nor shown as a question.

## 5. Running exactly what was approved, once

The dialog, the warnings and the execution share one immutable value, `Proposal { sql: Arc<str>,
target: WriteTarget, … }`. Nothing formats, trims or rewrites `sql`.

`WriteTarget` has everything that identifies the connection: engine, host, port, database, URL without
password, user, TLS, SSH, environment and read-only mark. `same_destination` is not enough, because it
ignores the user and the environment. The name is also compared, as it is what the user recognises.

When the button is pressed:

1. The proposal is *taken out* of memory. There is no second one to run, whatever the disk says.
2. Expiry is checked, with both the monotonic clock and the wall clock.
3. The permission and the connection are read again from disk, and `WriteTarget` must be equal.
4. It is claimed on disk, `pending → running`. If not exactly one row changes, stop.
5. The history entry is written. If it cannot be, nothing runs.
6. A new session is opened for this only, never the one of a console. Secrets come from
   `resolve_version`, so they belong to that same version of the connection. An unknown SSH server or
   a missing password fails; it asks nothing halfway.
7. It runs ([section 6](#6-transaction)). The permission and target are read again every 500 ms and
   just before `COMMIT`. A change cancels and undoes everything.

The approver remembers the ids it has already seen, so a restored or copied row is not shown twice. An
instant remains between the last check and the `COMMIT`; it cannot be removed, only documented. Nor can
DB Craft know if the same address now leads to another server.

## 6. Transaction

One transaction, `READ COMMITTED READ WRITE`, for all the statements. Any error undoes everything.

**Admitted**, by the first words. Anything else is refused before asking the user (decision A):

- `INSERT`, `UPDATE`, `DELETE`, `MERGE`, `TRUNCATE`, and a `WITH` that writes;
- `CREATE`, `ALTER`, `DROP` of tables, indexes, views, sequences, types and schemas; `COMMENT ON`.

**Refused**, and returned as a script:

- `BEGIN`, `COMMIT`, `ROLLBACK`, `SAVEPOINT`, `PREPARE TRANSACTION`… The transaction is DB Craft's.
- What cannot run in one: `CREATE INDEX CONCURRENTLY`, `VACUUM`, `CREATE DATABASE`, `ALTER SYSTEM`…
- `SET`, `COPY`, `ATTACH`, `PRAGMA`, `DO`, `CALL`, functions, triggers, roles, `GRANT` and extensions.
- The functions that `guarded_functions.rs` forbids, except `nextval` and `setval`, which are normal
  when writing. Parameters without a value.

**Reading the text is not the defence.** The engines also have to agree:

- PostgreSQL: each statement goes through `prepare`, which refuses more than one. The transaction id
  is taken at the start and compared before `COMMIT`: if it changed, the text got out of the
  transaction, and the result is `unknown`. `standard_conforming_strings` is on.
- SQLite: `prepare` of `rusqlite` 0.41 also refuses more than one. An authorizer denies transactions,
  savepoints, `ATTACH`, `PRAGMA` and extensions, and `is_autocommit` is checked after each statement.
- The lexer of DB Craft differs from the engines in two places found while writing this. PostgreSQL
  also ends a `--` comment at a lone carriage return, and SQLite does not nest `/* */`. Both could
  hide a statement from the warnings, so a lone carriage return and a nested comment in SQLite are
  refused.

**Limits while running:** 5 s waiting for a lock, 30 s per statement, 60 s in total. «Detener» works
until the `COMMIT` is sent. Closing the application asks first, and undoes it.

**`COMMIT` without an answer.** `doubt.rs` already tells it apart. The result is `unknown`, for the
user and the agent, and nothing is retried. Later, PostgreSQL could be asked with `txid_status` whether
that transaction was saved, on request of the user. It is not in the first version.

Not everything can be undone: values taken from a sequence, and whatever a trigger does outside the
database.

## 7. What the user sees

The question never opens by itself: it would take the keyboard from whoever is typing. A notice appears
with «Revisar», the taskbar is asked for attention, and the panel shows how many are waiting. The user
opens it. They are reviewed one by one.

```text
Un agente quiere cambiar datos

  Conexión   ventas · PostgreSQL
  Base       app en db.interna:5432, usuario «ana», por SSH con bastion
  Entorno    staging
  Pide       claude-code 2.1 (nombre sin verificar)
  Motivo     «Corregir los pedidos duplicados» (lo dice el agente)
  Caduca en 8:12

  ⚠ Sentencia 2: este DELETE no tiene WHERE: borrará todas las filas de la tabla.
  ⚠ Hay 1 carácter invisible, marcado en rojo.

  2 sentencias · 14 líneas                                           [Copiar SQL]
  ┌──────────────────────────────────────────────────────────────┐
  │ 1  UPDATE pedido SET estado = 'nulo' WHERE id = 7;           │
  │ …                                                            │
  └──────────────────────────────────────────────────────────────┘
  Si cambia más de 20 filas, se deshace todo.
  Los triggers y los borrados en cascada pueden cambiar otras filas, que no se cuentan.

  [Rechazar]  [Rechazar y quitar la escritura]            [Aprobar y ejecutar]
```

- The focus starts on «Rechazar» (`question::start_at`). Escape and closing the dialog put it off: the
  proposal keeps waiting and expiring. Clicking outside does nothing.
- Enter never approves, not even with the focus on the button. Mouse or Space, as with SSH
  fingerprints, after 0.6 s **and once the end of the SQL has been on screen**. Until then:
  «Baja hasta el final para poder aprobar».
- The whole SQL is there, with line numbers and long lines wrapped, so nothing is left at the side. No
  «…». Comments look like comments, so SQL hidden among them does not pass for code.
- `assess_risk` gives the warnings for `UPDATE`/`DELETE` without `WHERE`, `DROP`, `DROP COLUMN` and
  `TRUNCATE`, always with the statement number. A new one covers `DROP … CASCADE` and
  `TRUNCATE … CASCADE`. No warnings does not mean safe, and the dialog never says «seguro».
- If something changes while it is open, it stops being approvable and says why.
- After: rows affected by each statement, or the error and «No se cambió nada», or «No se sabe si los
  cambios quedaron guardados», which stays until the user closes it.

**Rows affected.** Nobody knows the number before running, and running it to undo it would happen
without approval. An `EXPLAIN` is only a guess. So `max_rows` is mandatory when rows are written, the
user sees it, and DB Craft enforces it: more rows than that, added over all the statements, undo
everything. `TRUNCATE` and `DROP` give no number, and the dialog says so.

**Misleading text.** Everything that comes from the agent (SQL, reason and client) and the connection
name is drawn like this. «Copiar SQL» copies the original.

- Direction marks, zero-width and control characters, unusual spaces, tags, variation selectors and
  whatever the font cannot draw appear as `⟦U+202E⟧`, in red, and count in a warning.
- Outside strings and comments, any letter that is not Latin is marked too: a Cyrillic `а` in a table
  name looks like the Latin one. `ñ` and accents are not marked. Inside strings, other alphabets are
  normal and are not marked, so a lookalike there can go unnoticed.
- NUL and control characters other than tab and line breaks are refused before asking.

## 8. Limits

| Limit | Value |
|---|---|
| SQL | 16,000 bytes and 50 statements. A person has to read it; more comes back as a script |
| Reason | 300 characters |
| Waiting | 3 per server process, 5 in total |
| Expiry | 10 minutes from its creation, also while the dialog is open |
| The same SQL after a rejection | Refused until the application closes, on that connection, ignoring spaces and comments |
| 3 rejections in a row on a connection | Refused for 10 minutes |

The approver keeps the counts, because starting another server would reset them. Expired proposals do
not count as rejections.

## 9. History

- The server records `propose_write` in `agent_activity`, as any call.
- The approver adds another entry with the decision. For an approval it is written **before** running
  and completed after, so a crash leaves «No se sabe si se guardó».
- New outcomes: written, rejected, expired, void, unknown. 0.3.0 shows the ones it does not know as
  «Error».
- The SQL is kept with recognised credentials masked, as now, and 16,000 bytes always fit whole. Other
  values stay in it. No hash of the original is kept: it would help to guess what was masked.
- If a credential is recognised, the dialog shows it, since it has to show what will run, and warns
  that the agent and its provider already know it.
- The row with the sealed SQL is deleted once the answer is read, or an hour later.
- Errors and logs never have the SQL. It does not go into the history of the consoles.

## 10. Tests and tasks

### Test plan

Temporary `DBCRAFT_DATA_DIR`, a vault in memory and `wk_mcp` only.

- **Permission:** a 0.3.0 database gives no write grant; damaged values give none; each field of
  `WriteTarget` lowers the permission, also when 0.3.0 changes it; `prod` in every path.
- **Channel, with two real processes:** closed application, two windows, approver killed while waiting
  and while running, withdraw against approve many times, altered, copied and restored rows, forged
  answers and approvals written by hand in the database: zero executions.
- **Same bytes:** what the engine receives is the slice of what was shown, with CRLF, accents, long
  text and odd comments.
- **Voiding:** each field changed, permission withdrawn and expiry; before the click, between the click
  and opening, while running and before `COMMIT`.
- **Engines (live PostgreSQL and SQLite):** error in the last statement, deferred constraint that
  fails at `COMMIT`, `max_rows` exceeded, lock timeout, every refused statement, attempts to leave the
  transaction, and a proxy that cuts at `COMMIT`: `unknown`, and exactly one execution.
- **Interface:** held Enter, reflex Enter, Space before time, double click, Tab, Escape, a notice that
  arrives while typing, long SQL not read to the end, each misleading character, two proposals in a row.
- **Agent:** each status, no secret or address in any answer, limits, and the old tools unchanged.
  `no_way_to_write.rs` still passes and also forbids the approver's API.
- An independent review that attacks it, before publishing.

### Tasks

| # | Task | Files | After |
|---|---|---|---|
| 1 | `Write` level, `WriteTarget`, writer port and its call through the registry. `Write` cannot be chosen in the interface yet | core: `domain/agent_access.rs`, `domain/write_target.rs`, `ports/approved_write.rs`, `ports/driver.rs`, `services/registry.rs`; ui: `state/confirm.rs` | — |
| 2 | Review of the SQL: admitted, warnings, engine differences, fingerprint for repeats | core: `services/write_review.rs`, `services/sql_safety.rs` | — |
| 3 | Text with nothing hidden | core: `services/visible_text.rs` | — |
| 4 | Permission on disk, triggers and outcomes | storage: `agent_access.rs`, `agent_activity.rs`, a 0.3.0 fixture | 1 |
| 5 | Proposals: seal, table, states and approver lock | storage: `proposals/{mod,seal,approver}.rs`, `store/lock.rs` | 1 |
| 6 | PostgreSQL writer | postgres: `approved_write.rs`, `driver.rs`, `guarded_functions.rs` | 1, 2 |
| 7 | SQLite writer | sqlite: `approved_write.rs`, `driver.rs` | 1, 2 |
| 8 | The two tools | mcp: `tools/{propose,definitions,mod}.rs`, `gate.rs`, `limits.rs`, `protocol/era.rs`, `tests/no_way_to_write.rs` | 2, 4, 5 |
| 9 | Approver: polling, checks, execution, limits | ui: `runtime/write_desk.rs`, `runtime/write_run.rs`, `app/agent_writes.rs`, `app.rs` | 4–7 |
| 10 | Dialog and notice, with invented proposals until 9 is ready | ui: `state/write_review.rs`, `views/write_dialog.rs` | 1–3 |
| 11 | «Escritura» in the panel, and the new outcomes | ui: `views/agents/{access,activity}.rs`, `state/agents.rs`, `app/agents.rs` | 4, 9, 10 |
| 12 | End to end tests, `MCP.md`, `AGENTS.md`, changelog | mcp and ui tests, docs | 11 |

In parallel: 1, 2 and 3; then 4, 5, 6, 7 and 10; then 8 and 9. Task 11 goes last on purpose: until
then nobody can turn the feature on. `AGENTS.md` keeps its rule that `dbcraft-mcp` never writes, and
gains one: an approval only exists in the memory of the application.

## 11. Decisions for the user

**A. What an agent may propose in the first version.** Recommended: rows and structure (tables, indexes,
views, sequences, types, schemas). Functions, triggers, `DO`, `CALL`, roles and permissions only as a
script: they run code later or decide who can enter, and that is hard to judge in a dialog.

**B. Connections without an environment.** Recommended: ask for one before turning «Escritura» on. DB
Craft only blocks production if the connection is marked, and an unmarked production is the most
expensive mistake here.

**C. DB Craft closed.** Recommended: refuse. The alternative is to keep proposals for the next start,
which means questions about something asked long ago and SQL recoverable from disk.

**D. «Escritura» includes «Lectura».** Recommended: yes, one scale from less to more. Error messages
and affected rows already reveal data, so «writes but does not read» would promise too much.

**E. A maximum of rows, mandatory and enforced.** Recommended: yes. The cost is that an agent that
counts badly has to propose again.
