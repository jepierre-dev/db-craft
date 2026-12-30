# Agent writes with the user's approval (0.4.0)

Status: implemented, waiting for the independent review. Base: `99c3799`.

An agent proposes SQL. DB Craft shows it, and runs it only after the user approves it there. What the
user decided is in [section 11](#11-decisions-of-the-user).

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
  *less* access (its test `an_unknown_level_means_no_access` already covers this value). The text stays
  there, so «Escritura» is valid again, without asking, when 0.4.0 comes back, unless the level or the
  connection were changed meanwhile.
- Whatever lowers a level is one `UPDATE` with the levels above it in its `WHERE`
  (`lower_agent_access`), so it can never raise one that another window has just taken away. A choice in
  the panel says which connection and level were on screen (`change_agent_access`), and so do the answers
  to the questions about writing and about reading production. Raising needs both to be the stored ones
  still, compared in one Immediate transaction (`grant_as_shown`): if not, nothing is given and the user
  is told why. Lowering always works.
- `effective()` never returns `Write` in production. There, `Write` counts as an unconfirmed `Read`,
  which is «Solo esquema». No confirmation can raise it.
- `Write` is lowered to `read` on disk when the engine, host, port, database, URL, user, TLS, SSH or
  environment of the connection changes, or its read-only mark. It is a trigger, so it also works if
  0.3.0 makes the change. Leaving production does not bring the permission back. The new
  trigger needs a new name: `CREATE TRIGGER IF NOT EXISTS` does not replace the ones 0.3.0 created.
- It cannot be turned on for a connection that is read-only, in memory, in production, or without an
  environment (decision B). Turning it on asks first, starting at «Cancelar». There the panel shows it
  greyed, and pressing it says why and what to do.
- When a permission changes in the panel, the approver looks at once instead of at its next turn, so an
  agent is not told that DB Craft is closed right after being allowed.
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
  the public key and the id, in the only row of `agent_approver`. The private key never leaves its
  memory. If it sees another key there, it gives up and becomes the approver again.
- The server seals the proposal with X25519, HKDF-SHA256 and AES-256-GCM (all in `aws-lc-rs`, already a
  dependency), and authenticates the proposal and session ids. Inside goes a random key for the answer,
  and also the creation time and the id of the server process: the expiry and the limits use those, not
  what the row says. If the times of the row are not the same, the proposal is void.
- Closing the application makes every proposal on disk unreadable for good. The vault is not used, so
  it asks nothing. An answer invented by editing the database does not open, and the server says
  «unknown» instead of believing it.

**Table `agent_proposals`.** In clear: id, approver session, state, creation and expiry times. Sealed:
connection, SQL, `max_rows`, client, reason and answer. States:

```text
pending ─┬─ claimed by the approver ─ running ─┬─ done
         ├─ rejected    (or not allowed)       ├─ failed   (nothing saved)
         ├─ expired                            └─ unknown
         ├─ void        (connection or permission changed, or the application closed)
         └─ withdrawn   (the client cancelled or left)
```

Each arrow is `UPDATE … WHERE id = ? AND state = ?` and must change exactly one row. That settles
withdrawing against approving. How each one ends in the history is in [section 9](#9-history).

`NotAllowed` is an answer of the application without asking the user, for example because too many are
waiting. On disk it is `rejected`, and only the sealed answer tells them apart.

**Polling.** On a thread of its own, `dbcraft-writes`, without repainting unless something is new. While
some connection has `Write` it looks once a second, also without news: proposals expire, and
permissions and connections change. Without any, it lets the lock go and only looks every 5 seconds
whether that has changed, because another window can turn the permission on.

A proposal sent in the instant when a window takes over from another is sealed for the last one. It is
`void`, and nothing runs. If somebody replaces the published key (`Polled::replaced`), the window gives
up what was waiting and becomes the approver again.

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

One lie to the agent is also possible. An answer without the seal is only believed when it says `void`
and the approver is no longer the published one, because the next approver cannot sign for the last. So
a program that, once the change is past its last check, writes `void` in the row **and** replaces
`agent_approver`, makes an executed change look void, if the server never saw it running. The agent
could then propose it again, and the user would be asked again. It runs nothing, and the history of the
application still says what happened. Altering only the row gives `unknown`.

## 4. The tools

- `propose_write(connection, sql, max_rows, reason?)`: validates, delivers, waits up to 25 s and
  returns the answer, or `pending` with an id. Clients usually give up after 60 s.
- `check_write(proposal)`: waits up to 25 s for the answer. It only knows the proposals of its own
  process, so an agent cannot look at those of another.

They are always listed, like the others. `propose_write` is marked `readOnlyHint: false`,
`destructiveHint: true`, `idempotentHint: false`. `check_write` changes nothing, so it keeps the marks
of a read, and clients need not ask before each wait. The six tools of 0.3.0 do not change, except that
`list_connections` explains `write`. The instructions of the server, which said «Todo es de solo
lectura», do.

Cancelling either call, or closing the client, withdraws a pending proposal. Once running, only the
user can stop it. If the server is killed it cannot withdraw anything: the proposal waits until it
expires, and the user may still approve it.

The answer is given even if the permission was withdrawn meanwhile: an agent that did not know that its
change was saved could propose it again.

| Status | What it says |
|---|---|
| `pending` | Waiting for the user. Use `check_write`; do not propose it again |
| `running` | Approved, and not finished yet. Use `check_write` |
| `done` | Approved and saved, with the rows affected by each statement |
| `rejected` | The user said no. Do not insist or rephrase it |
| `expired`, `void`, `withdrawn` | Not run. `void` says that something changed, never what, except for a local database that is busy or cannot be used: then it says so, and that the change has to be proposed again. It is everything that stops it before it is claimed: connection, permission, another change still running, DB Craft closed, or that database |
| `failed` | Approved and claimed, and nothing was saved: an error at statement N, too many rows, a time limit, no connection, «Detener», DB Craft closing, or a connection or permission that changed while it ran. The message of the engine, with the passwords of the connection masked, **may contain values of rows**, as in `Key (email)=(…) already exists`. If the server did not confirm that it was undone, it says so and not to propose it again |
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
4. It is claimed on disk, `pending → running`. If not exactly one row changes, stop. Only what the
   button took out of memory gets here: nothing else calls `claim`.
5. The history entry is written. If it cannot be, nothing runs.
6. A new session is opened for this only, never the one of a console. Secrets come from
   `resolve_saved`, which gives them with the details they belong to, and those must be the same
   `WriteTarget` again. An unknown SSH server or a missing password fails; DB Craft asks nothing
   halfway, though the vault of the system may. All this has 60 s.
7. It runs ([section 6](#6-transaction)). The permission and target are read again every 500 ms and
   just before `COMMIT`. There, `CommitPermit` also asks `proposal_is_running(id)`: if somebody touched
   the row, the change must not be saved. Any of this cancels and undoes everything. So does a
   failure to read them. SQLite may ask for the permit several times: it cannot wait for a reader with
   the permit already given, so it asks again before each new try of the `COMMIT`.

Up to step 4 nothing has been claimed, and what stops it leaves the proposal `void` or `expired`. From
there on it is `failed`, with nothing saved, or `unknown`. The user is told which one it was: a busy local
database is said to be busy, and not that the agent took its proposal back.

Another program may hold the local database for longer than the 5 s that SQLite waits. Those are the
sleeps it asks for, so on a slow computer they take longer. Two rules follow, because the thread of the
approver is also the one that stops what is running:

- The user is told how it ended before anything is written: first the dialog, then the history, then the agent.
- That thread never waits for the local database while something runs. The history, the answers and taking
  away the permission go to lists. Each look tries them for 50 ms, and what is left is for the next one, until
  DB Craft closes. Only then does the history go on saying that nobody knows. The user is told that the
  database is busy when it has been so for 5 s. A permission that the user took away is gone at once for the
  proposals that wait, even if it is not written yet. Writing it is tried until it is done, and closing the
  window before that asks first: «Todavía no se ha guardado que los agentes dejen de escribir…».

Only an approval waits the 5 s, to claim the proposal and to write its entry: nothing else runs then, so there
is nothing to stop. If it does not get through, neither the user nor the agent is told to try again, because
the proposal is void: the agent has to propose it again.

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
- `CREATE TABLE … AS WITH x AS (DELETE …)` and the like: they change rows that nobody would count.
- In PostgreSQL, the functions of `services/postgres_functions.rs`, in core. `review_write` looks for
  them, so the server answers `blocked` without gaining any way to write, and the approver checks it
  again. The writer must call `forbidden_in_write` too. It is the list for reading plus `setval`, whose
  effect stays when the change is undone; `nextval` stays allowed, because many ordinary writes take a
  number from a sequence. A name before a parenthesis counts as a call, so `INSERT INTO dblink_log (…)` is
  refused as well, and so is the attribute notation `(x).f` and `s.f`, which Postgres resolves to
  `f(x)`.
- Parameters without a value.

**Reading the text is not the defence.** The engines also have to agree:

- PostgreSQL: each statement goes through `prepare`, which refuses more than one. The transaction id
  is taken at the start and compared before `COMMIT`: if it changed, the text got out of the
  transaction, and the result is `unknown`. `standard_conforming_strings` and `client_encoding` are
  checked together with the `prepare` of each statement, by the same `preamble.rs` as the consoles: if a
  trigger or a function changed them, everything is undone and nothing is restored. Deferred constraints
  are checked with `SET CONSTRAINTS ALL IMMEDIATE` before asking for the permit, while there are still
  limits and it can be cancelled.
- PostgreSQL only tells the rows of the last part of a statement: `WITH x AS (DELETE …) SELECT count(*)`
  says one. So every statement that writes rows is counted with the difference in
  `pg_stat_xact_user_tables`, whatever its form. With `track_counts` off, every change of rows is refused.
- SQLite: `prepare` of `rusqlite` 0.41 also refuses more than one. An authorizer denies transactions,
  savepoints, `ATTACH`, `PRAGMA` and extensions, and `is_autocommit` is checked after each statement.
- The lexer of DB Craft differs from the engines in two places found while writing this. PostgreSQL
  also ends a `--` comment at a lone carriage return, and SQLite does not nest `/* */`. Both could
  hide a statement from the warnings, so a lone carriage return and a nested comment in SQLite are
  refused. The lexer now reads as the engine that runs the SQL (`tokenize_for`), and so do
  `ApprovedWrite` and `visible_sql`.

**Limits while running:** 5 s waiting for a lock, 30 s per statement, 60 s in total. PostgreSQL applies
none of them to the `COMMIT`, so that has 30 s more, and then the result is `unknown`. «Detener» works
until the `COMMIT` is sent. Closing the application asks first, and undoes it: it waits up to 5 s for
that. If not even that is enough, the history keeps saying that nobody knows.

**`COMMIT` without an answer.** `doubt.rs` already tells it apart. The result is `unknown`, for the
user and the agent, and nothing is retried. Later, PostgreSQL could be asked with `txid_status` whether
that transaction was saved, on request of the user. It is not in the first version.

**Cancelling.** In PostgreSQL a request to cancel travels on a connection of its own and stops whatever the
session is running when it arrives. So whoever cancels only leaves a mark, and the writer is the only one that
asks the server: first it stops sending, then it asks and waits until the request has arrived, and only then
it sends the `ROLLBACK`. Before the `COMMIT` it closes the door in one step: either somebody had asked, and it
is undone, or nobody can any more, and no request is ever sent. If it is not known whether a request arrived,
nothing else is sent and the connection is closed: without a `COMMIT`, nothing is saved. In SQLite the
mark and the interruption belong to the operation, and the limit of time shares with them the only function
that SQLite lets watch its progress.

**After a cut.** Closing the connection saves nothing, but PostgreSQL does not notice it while a statement
runs, and until then it keeps the transaction open, with its locks: the next proposal on those rows can fail
waiting for them. So the transaction sets `client_connection_check_interval` to 1 s, only for itself and
without raising a lower value, and the server notices in about a second, also when an SSH tunnel is cut. It
exists since version 14, and the server refuses it where its system cannot tell it that a connection was
closed, as on Windows. Only trying it tells, so it goes with the `BEGIN`, before anything approved: if that
fails, the transaction is begun again without it. There, or if a pooler or a network that went silent keeps
the connection open, it lasts until the statement ends, usually 30 s at most.

«Se deshizo todo» is only said when the server confirmed the `ROLLBACK`. If not, the result is still `failed`,
because nothing is saved without the `COMMIT`, but the user reads that the database may take a few seconds to
let the data go, and the agent that it must not propose it again, nor another change of the same data, until
the user asks (`WriteError::Unconfirmed`). The history says «Error» in both cases.

Not everything can be undone: values taken from a sequence, and whatever a trigger does outside the
database.

## 7. What the user sees

The question never opens by itself: it would take the keyboard from whoever is typing. A notice appears
with «Revisar», the taskbar is asked for attention, and the panel shows how many are waiting. The user
opens it. They are reviewed one by one.

```text
Un agente quiere cambiar datos

  Conexión   ventas · PostgreSQL
  Servidor   db.interna:5432 · cifra y comprueba el servidor
  Túnel SSH  ana@bastion:22
  Base       app · usuario «ana»
  Entorno    staging
  Caduca en  8:12

  Este mismo cambio está propuesto dos veces. Aprobar esta no responde a la otra; …

  ┃ Lo que dice el agente, sin comprobar
  ┃ «claude-code 2.1»
  ┃ «Corregir los pedidos duplicados»

  ⚠ Sentencia 2: este DELETE no tiene WHERE: borrará todas las filas de la tabla.
  ⚠ Hay 1 carácter invisible, marcado en rojo.

  2 sentencias · 14 líneas                                           [Copiar SQL]
  ┌──────────────────────────────────────────────────────────────┐
  │ 1  UPDATE pedido SET estado = 'nulo' WHERE id = 7;           │
  │ …                                                            │
  └──────────────────────────────────────────────────────────────┘
  Si cambia más de 20 filas, se deshace todo.
  Las filas que cambien por triggers, por reglas o en cascada también cuentan para el máximo.

  Faltan 12 líneas por ver.  [Ir a la primera]

  [Rechazar]  [Rechazar y quitar la escritura]            [Aprobar y ejecutar]
```

- The focus starts on «Rechazar» (`question::start_at`). Escape and closing the dialog put it off: the
  proposal keeps waiting and expiring. Clicking outside does nothing.
- Enter never approves, not even with the focus on the button. Mouse or Space, as with SSH
  fingerprints, after 0.6 s **and once every line has been seen** (below). Rejecting, stopping and
  closing a result wait for those 0.6 s too, so that a press meant for something else does not answer.
- The 0.6 s start again when the window gets the focus back, and a press that began before they passed
  never approves, however long it is held: the click that brings the window to the front is no answer.
  Each frame adds 0.1 s at most, so what is pressed while the app is stalled is no answer either.
- Space only counts while the window has the keyboard of the system. The «press» that a screen
  reader orders on the button approves under the same conditions: 0.6 s, and every line seen.
- Page Up, Page Down, Home and End move the text: the mouse is not needed to get to the end.
- The connection and the time left are always in sight. If the window is so small, or the zoom so big,
  that the dialog does not fit, it says so at the top and cannot be approved. All of it can be scrolled.
- What the agent wrote, and the warnings, scroll with the SQL, because they can be long. The client and
  the reason go in a block with a background and a bar of its own, so a reason that breaks its lines to
  look like «Base …» stays inside. 300 characters of each are shown, and how many are missing.
- The server, port, database and user are the ones the driver would use, with everything a URL can hide
  (`?host=`, several servers, the ones by default): `ServerAddress`, compared with the parser of the
  driver by a test. The URL itself is shown below, without its password.
- The whole SQL is there, with line numbers and long lines wrapped, so nothing is left at the side. No
  «…». Comments look like comments, so SQL hidden among them does not pass for code.
- `assess_risk` gives the warnings for `UPDATE`/`DELETE` without `WHERE`, `DROP`, `DROP COLUMN` and
  `TRUNCATE`, always with the statement number. More cover `DROP … CASCADE` and `TRUNCATE … CASCADE`;
  a `MERGE` whose only effect is to delete; an `ALTER COLUMN … TYPE … USING` that can lose data; and the
  deletes a `WITH … SEARCH …` or a trailing `RETURNING 1 AS where` would otherwise hide, which are now
  detected so the warning is not silenced. No warnings does not mean safe, and the dialog never says
  «seguro».
- If something changes while it is open, it stops being approvable and says why.
- After: rows affected by each statement, or the error and «No se cambió nada», or «No se sabe si los
  cambios quedaron guardados», which stays until the user closes it.

**Every line seen.** `state/write_reading.rs` keeps which rows of the warnings and of the SQL have been
seen, and a line counts when all its rows have. A row is seen after 0.4 s whole on screen without
interruption: while the text slides, each one is there for an instant. It does not matter how the text
moves: End leaves the middle unseen, and so does dragging the bar. A frame adds 0.1 s at most: the time
without frames may have been spent behind another window.

- Whatever is painted over the dialog hides the rows below it. Notifications are not painted while it is
  open: they wait, and their time does not pass. Then the last four are shown, and how many more are in
  «Mensajes».
- While another program has the keyboard nothing is seen. DB Craft cannot know which part of its own
  window is covered by another one or out of the monitor: that part counts as seen.
- It starts from nothing if the size of the window, the zoom, the width of the text or the theme change,
  and also when the dialog is put off and opened again.
- The rows are measured when that changes, and not in each frame. A frame only touches what is on screen.
- The rows are cut from the text itself, and not from the glyphs of egui: several characters can be
  one glyph, and a text from right to left has more glyphs than characters. If the rows are not
  exactly the whole text, nothing is shown, the dialog says that it cannot show all of the SQL, and it cannot
  be approved.
- A blank at the end of a row is not seen, and in a quoted name or in a string it makes another name or
  another value. Where a row is cut depends on the width, the zoom and the font, so it is said where it is
  drawn: `views/write_dialog/code.rs` paints `¬` in the right margin of every row whose line goes on below
  and that does not end in a blank. The SQL never gets there, nothing in it has that background, and it is
  not in what is copied. A row with the sign cut off does not count as seen. Above the SQL, only when
  there is a sign, one line says what it means, and it has to be seen too.
- The sign tells a blank from none, but not how many there are nor which ones. So `visible_text.rs` marks in
  red, inside the quotes, every tab and line break, and a space after another blank. The dialog counts
  them as invisible characters. One space alone has no mark, also next to a quote. The layout outside the
  quotes, and in comments, has no marks.
- The names, the reason and the warnings are wrapped by egui and have no sign: there, two texts that differ
  in one blank where a row is cut, or in how many there are, can look the same.
- **Limit.** A string of several lines, such as the body of a letter, is shown with its layout and without
  those marks. In one, a tab looks like spaces, CRLF like LF, and the blanks at the end of a line are not
  seen. A quoted name has no such exception.
- It proves that the lines were in front of the user, not that somebody read them.

**The same change twice.** An agent that got no answer, or that insists, can get a change approved twice
that was only meant to happen once. The same change is the same `Destination` and the same
`WriteFingerprint`. The destination is the whole `WriteTarget` except the name of the connection, so an
answer is only for the place that the dialog showed: a connection that now leads to another database is
asked again, and one that comes back, or was only renamed, is remembered. It is kept as a number, made with
a key that ends with the program, so that no address, user or password hidden in a URL stays in memory for
it. The fingerprint is the SQL without counting blanks, comments, empty statements and the case of what is
not quoted. `max_rows` and the reason do not count. The dialog says whether another one is waiting, and
whether one was approved in the last 60 minutes (the last 50) and how it ended. Approving one leaves the
others; rejecting one rejects all of them, as one rejection. All of it is in the memory of the approver
and ends with it.

**Rows affected.** Nobody knows the number before running, and running it to undo it would happen
without approval. An `EXPLAIN` is only a guess. So `max_rows` is mandatory when rows are written, the
user sees it, and DB Craft enforces it: more rows than that, added over all the statements, undo
everything. `TRUNCATE` and `DROP` give no number, and the dialog says so.

The count is every row the statement touches, not only the ones named in it. `WriteReport::elsewhere` says
how many were not, and both the user and the agent read it.

- **SQLite.** `total_changes()` has the rows of cascades and triggers, but not the ones that `REPLACE`
  takes out of the way. SQLite passes that mode on to the triggers, and they can have their own. While it
  prepares the statement, the authorizer hears in which tables it and its triggers write (`replaced_rows.rs`).
  The ones where something may be replaced are counted before and after, against what `update_hook`
  announced. Nothing is announced of a table without `rowid`, so there the count can only be too high.
- **PostgreSQL.** The difference in `pg_stat_xact_user_tables` has cascades, triggers and rules, but not
  foreign tables, the catalogue nor `TRUNCATE`. The locks say the rest (`row_tally.rs`, `emptied.rs`): a
  statement whose targets are foreign or in the catalogue, also through a view or a rule, is refused before
  it runs. If a statement of rows leaves a new `AccessExclusiveLock` on a table that already existed, or one
  that was locked changes its file or gets smaller, a trigger emptied it, and everything is undone.
  `COMMENT` and `ALTER SCHEMA … RENAME` leave a table of the catalogue locked, so from then on its own rows
  are counted too.
- **What is left.** A trigger that writes in a foreign table is only known afterwards, and what it did in
  the other server stays. A function that turns `track_counts` off inside, for which it needs a superuser,
  hides its rows; a trigger whose function has it in its definition is refused.

When a count cannot be trusted, the change is undone rather than saved with a wrong number. The numbers
already taken from a sequence never come back, and the result of an undone change says so. This is also why
`setval` is not admitted: it could not be undone.

**Children that would lose rows.** Before asking, the dialog names the tables reached by foreign keys.

- SQLite runs the statements on an empty copy of the schema in memory, because each one can change what the
  next one finds. The tables are copied one by one: one that this engine cannot make, because it uses a
  function or a collation of another program, is left out. A `DROP TABLE` that would change rows of other
  tables is refused without asking: it is almost always the agent making a table again, and nobody expects
  that to delete the rows of others. The tables that change with a key (`ON UPDATE`) are the ones that SQLite
  says it would write in, when it prepares the statement on that copy (`key_changes.rs`).
- PostgreSQL follows `pg_constraint` from each table with a `DELETE`, or whose key an `UPDATE` may change,
  through `CASCADE`, `SET NULL` and `SET DEFAULT`. The tables are read in the text (`written_tables.rs`), and
  nothing is prepared, because that would already lock them. It needs a connection, so it asks the vault for
  the password; it never logs in to an SSH server for this, and only uses an open tunnel. It names up to 200
  tables.

**It never makes the user wait.** The thread of the approver is the one that stops, rejects and closes, so
nothing there waits for a server or for the vault. `write_lookups.rs` looks at the proposals in a task of the
runtime, one at a time and for 4 seconds each. There are never more than can wait (5). A proposal is not
shown until it has been looked at. If it is withdrawn, expires or loses its permission before, the task is
dropped and a result that comes late is ignored.

**The vault may ask the user something.** `vault_turn.rs` lets only one reading run at a time, and keeps the
turn until the vault answers, even if nobody waits for it any more. A reading to look at a proposal does not
wait for its turn: without it, the proposal says that it could not be checked. If the reading takes a second or
fails, that connection is not read again to look for 10 minutes. An approved change waits for its turn, and
always reads.

If the rehearsal fails or is cut, `Foresight::incomplete` is set, and the change is still asked: the count
while running does not depend on it. The dialog has a line that must be seen, «No se pudo comprobar qué
otras tablas cambian.», and the agent reads the same in the answer (`ProposalAnswer::Done::unchecked`).

The rule is that whatever is not known is said. The database is looked at before the change runs, so an
earlier statement can change what a name means. In PostgreSQL, `earlier.rs` has the list of the ones that
cannot: `CREATE TABLE` with only its own columns, `ALTER TABLE` that adds, alters or drops without touching
keys, indexes, sequences, comments and `TRUNCATE`. After any other one (a view, a temporary table, `RENAME`,
`LIKE`, `ATTACH`, a rule, `SELECT … INTO`), nothing is known of the rows that come later. A view, a rule or a
foreign table in any of the tables that are reached, and a table that is not there, are not known either. In
SQLite the rehearsal follows the names by itself, and only a view or a table that is not there is not known.

**Misleading text.** Everything that comes from the agent (SQL, reason and client), the connection
name, and the names of tables in warnings and errors are drawn like this. «Copiar SQL» copies the original.

- Direction marks, zero-width and control characters, unusual spaces, tags, variation selectors and
  whatever the font cannot draw appear as `⟦U+202E⟧`, in red, and count in a warning.
- Every accent written apart from its letter is marked, wherever it is: the categories `Mn`, `Mc` and `Me` of
  Unicode. egui draws it with the font of the letter, and leaves it out without a word if that font does not
  have it, so `c` with U+0311 looked like `c`. Text with its accents apart, and languages that need these
  signs, such as Arabic with vowels, Hindi or Thai, show codes, but they can be approved and run as they are.
  Letters of a single character, such as `á`, `ñ` or `ộ`, are drawn. Each row is also clipped, with 4 px more
  for the Vietnamese capitals.
- In code, whatever is neither ASCII nor a Latin letter is marked too, also signs and the names between
  double quotes: a Cyrillic `а` in a table name looks like the Latin one, and `；` like `;`. So are the
  Latin letters that pass for another one, such as `ı`, `ſ`, `Ɩ`, `ǉ`, `Ð` or `Đ`. `á`, `ñ` and the like are not marked.
- In strings, comments, the reason and the names, other alphabets are normal. A letter of Cyrillic or
  Greek, full width or mathematics that looks like a Latin one is marked only if its word also has Latin
  letters: `'аdmin'` is, `'Иван'` is not. A sign drawn exactly like an ASCII one, such as U+2010 for `-` or
  U+037E for `;`, is always marked, because it changes what a comparison finds.
- Limit: in strings, comments and names, other characters with the same drawing are not marked, such as the two
  `µ`, `Γ` and the Cyrillic `Г`, `Ð` and `Đ`, or `ħ` and U+045B. `drawn_tests.rs` has the whole list, and fails if it grows.
- Not marked, and it can go unnoticed: a word made only of look-alikes in a string; `ı` and the like in a
  string, because Turkish uses them; other alphabets (Armenian, Cherokee…) in strings; letters with dots
  or accents that are easy to miss; `l`/`1` and `O`/`0`; a space at the end of a quoted name; and the
  order in which right-to-left text is drawn. It is not the whole list of confusables of Unicode.
- NUL and control characters other than tab and line breaks are refused before asking.

## 8. Limits

| Limit | Value |
|---|---|
| SQL | 16,000 bytes and 50 statements. A person has to read it; more comes back as a script |
| Reason | 300 characters |
| Waiting | 3 per server process, counting the one that is running, and 5 in total |
| Expiry | 10 minutes from its creation, also while the dialog is open |
| The same SQL after a rejection | Refused until the application closes, on that destination, ignoring spaces and comments |
| 3 rejections in a row on a connection, wherever it leads | Refused for 10 minutes |

A rejected change with a small variation (`"t"` for `t`, `main.t`, one more parenthesis) is another change,
and is asked again. Telling whether two texts do the same needs the engine, and a guess would refuse
changes that nobody rejected. The pause after 3 rejections is what stops it.

The approver keeps the counts, because starting another server would reset them. Expired proposals do
not count as rejections, and an approval starts the count of rejections again. The one that is running
counts as waiting. If another window takes over, it starts from zero.

## 9. History

- The server records `propose_write` in `agent_activity`, as any call. Its entry stays open
  («Sin terminar») until the proposal ends, however many calls that takes, and then has that outcome.
  Each `check_write` has an entry of its own, with the connection.
- The approver adds another entry, `answer_write`, with the decision. For an approval it is written
  **before** running (`begin_agent_write`) and completed after, so a crash leaves «No se sabe si se
  guardó».
- What the agent reads of a failure is the message of the engine about its SQL, with the secrets of the
  connection masked. Problems opening the connection are only explained to the user.
- Each end has its own outcome, given by `ProposalAnswer::outcome` and `ProposalStatus::outcome`. 0.3.0
  shows the new ones as «Error».

  | End of the proposal | Outcome | Shown as |
  |---|---|---|
  | `done` | `Written` | Guardado |
  | `rejected` | `Rejected` | Rechazado |
  | `rejected`, not allowed | `Denied` | Denegado |
  | `expired` | `Expired` | Caducado |
  | `void` | `Void` | Anulado |
  | `withdrawn` | `Cancelled` | Cancelado |
  | `failed` | `Failed` | Error |
  | `unknown` | `Unknown` | No se sabe si se guardó |

- While it is `pending` there is no outcome yet. The approver cannot tell a withdrawn proposal from an
  altered one: it records both as `Void`, and the entry of the server says which.
- The SQL is kept with recognised credentials masked, as now, and 16,000 bytes always fit whole. Other
  values stay in it. No hash of the original is kept: it would help to guess what was masked.
- If a credential is recognised, the dialog shows it, since it has to show what will run, and warns
  that the agent and its provider already know it.
- The row with the sealed SQL is deleted once the answer is read, or an hour later.
- The last 2,000 calls are kept and, apart from them, the last 500 changes that the user approved: an
  agent can make as many calls as it wants without pushing those out. 0.3.x does not know the difference,
  and deletes them with the others if it is used again.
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
  arrives while typing, long SQL with lines not seen (End, keys, bar, long lines, another size, another
  zoom, a notification or anything else over them), the click that brings the window back, each misleading
  character, two proposals in a row, the same change twice.
- **Agent:** each status, no secret or address in any answer, limits, and the old tools unchanged.
  `no_way_to_write.rs` still passes and also forbids the approver's API.
- An independent review that attacks it, before publishing.

The two processes are tested in `app/agent_process_tests.rs` of the UI: the window is the test, and the
server is the same program started again. `app/ssh_tests/writes.rs` does it through a tunnel, with the
SSH server of the tests.

### Tasks

| # | Task | Files | After |
|---|---|---|---|
| 1 | `Write` level, `WriteTarget`, writer port and its call through the registry. `Write` cannot be chosen in the interface yet | core: `domain/agent_access.rs`, `domain/write_target.rs`, `ports/approved_write.rs`, `ports/driver.rs`, `services/registry.rs`; ui: `state/confirm.rs` | — |
| 2 | Review of the SQL: admitted, warnings, engine differences, fingerprint for repeats | core: `services/write_review.rs`, `services/sql_safety.rs`, `services/postgres_functions.rs` | — |
| 3 | Text with nothing hidden | core: `services/visible_text.rs` | — |
| 4 | Permission on disk, triggers and outcomes | storage: `agent_access.rs`, `agent_activity.rs`, a 0.3.0 fixture | 1 |
| 5 | Proposals: seal, table, states and approver lock | storage: `proposals/{mod,seal,approver,sender}.rs`, `store/lock.rs` | 1 |
| 6 | PostgreSQL writer | postgres: `approved_write.rs`, `driver.rs` | 1, 2 |
| 7 | SQLite writer | sqlite: `approved_write.rs`, `driver.rs` | 1, 2 |
| 8 | The two tools | mcp: `desk.rs`, `tools/{propose,job,definitions,mod}.rs`, `gate.rs`, `reply.rs`, `server.rs`, `limits.rs`, `protocol/era.rs`, `tests/{proposals,no_way_to_write}.rs` | 2, 4, 5 |
| 9 | Approver: polling, checks, execution, limits | ui: `runtime/{write_desk,write_lookups,write_run,write_limits,vault_turn}.rs`, `app/agent_writes.rs`, `app.rs`, `app/shortcuts.rs`, `runtime/worker.rs`, `main.rs` | 4–7 |
| 10 | Dialog and notice, with invented proposals until 9 is ready | ui: `state/write_review.rs`, `views/write_dialog.rs` | 1–3 |
| 11 | «Escritura» in the panel, and the new outcomes | ui: `views/agents/{access,activity}.rs`, `state/{agents,confirm}.rs`, `app/agents.rs`, `runtime/write_desk.rs` | 4, 9, 10 |
| 12 | End to end tests, `MCP.md`, `AGENTS.md`, changelog | ui: `app/agent_process_tests.rs`, `app/ssh_tests/writes.rs`; docs | 11 |

In parallel: 1, 2 and 3; then 4, 5, 6, 7 and 10; then 8 and 9. Task 11 goes last on purpose: until
then nobody can turn the feature on. `AGENTS.md` keeps its rule that `dbcraft-mcp` never writes, and
gains one: an approval only exists in the memory of the application.

## 11. Decisions of the user

All approved as recommended.

- **A. What an agent may propose in the first version:** rows and structure (tables, indexes, views,
  sequences, types, schemas). Functions, triggers, `DO`, `CALL`, roles and permissions only come back as
  a script: they run code later or decide who can enter, and that is hard to judge in a dialog.
- **B. Connections without an environment:** one has to be chosen before turning «Escritura» on.
  Production is only blocked if it is marked, and an unmarked one is the most expensive mistake here.
- **C. DB Craft closed:** proposals are refused, not kept for the next start.
- **D. «Escritura» includes «Lectura»:** one scale, from less to more. Error messages and affected rows
  already reveal data.
- **E. A maximum of rows is mandatory and enforced.** An agent that counts badly has to propose again.
