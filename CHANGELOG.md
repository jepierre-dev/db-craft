# Changelog

All notable changes to **DB Craft** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- "Buscar actualizaciones", in `Ctrl+K` and at the bottom of the left bar. When there is a new version, it shows what it brings and opens its download page.
- The app also looks for a new version once a day. It says so before the first time, and it can be turned off. It only asks GitHub for the list of releases, so GitHub sees your IP address.
- `dbcraft --version` and `dbcraft-mcp --version`. On Windows, `dbcraft` has no terminal of its own and only answers to another program or a file, as in `dbcraft --version | more`.
- "Acerca de DB Craft", in `Ctrl+K` and by clicking the name of the app in the title bar: version, licenses, and links to the repository and to report a problem. It also has an optional link to support the project. It unlocks nothing, the app never reminds you of it, and it only opens your browser when you press it.
- "Agentes de IA" shows the connections in the same groups as the explorer. Each group says how many of them agents can use and up to which level, also when it is folded. Each connection shows its environment, whether it is read-only and its server. The filter also looks for the group, the server and the environment, without needing accents.
- The group of a connection is also shown in the activity of the agents, in the questions that give a permission and when a change is approved, to tell apart two connections with the same name. Agents receive it too, in `list_connections`.
- The questions that give agents a permission say the server, the database, the user and the environment of the connection, with any invisible or misleading character marked, as when a change is approved.
- Each package has `licenses/THIRD-PARTY.txt`, with the licenses and notices of what others made and is inside the programs: libraries, fonts, SQLite, the standard library of Rust and, on Windows, the C runtime of Microsoft. An update from the app does not replace that file yet: the one of each version is in its package.

### Changed
- The explorer folds a group with a click anywhere on its title, not only on the arrow.

### Security
- On Linux, another program of the same session could cut the app off from the accessibility service with one message, so a screen reader stopped reading it until the app was opened again, or, with a screen reader on, make it take up several GB of memory and even close (RUSTSEC-2026-0740 and 0741). It gave no access to your data. All earlier versions are affected.

### Fixed
- A key on its way to something else can no longer accept an unknown SSH server. If you were writing when the question appeared, an arrow or Tab could move the keyboard from "Cancelar" to the button that trusts the server, and a space pressed more than half a second later accepted it and saved its fingerprint, without you having read the question. Versions 0.3.0 to 0.4.0 are affected. If you use SSH tunnels and do not remember accepting a server, compare its fingerprint with whoever manages it: "Olvidar la huella guardada" in the connection makes the app ask again. A server whose key had changed could not be accepted this way.
- Now no question accepts anything until it has been on screen for 0.6 seconds without any key, also one that is held, and a click has to begin after that. If the app stalls just as the question appears, that time does not count. It is the same for SSH servers, changes and permissions of agents, production, deleting, quitting, discarding, applying edited rows, and installing a new version. "Cancelar" has the keyboard until then, and Escape always closes the ones that you opened. Everything can still be accepted with the keyboard alone, and the button that trusts a server or approves a change can now be pressed from a screen reader too.
- If a question appears while you write in the connection form, the form says next to the field that something was lost. A password with letters missing is emptied, because you could not see it, and the form keeps saying so until you erase what you wrote after that. Until now, nothing said it.
- When the passphrase of an SSH key is asked for, the question says so if you began to write before it could take the keys.
- On a Mac, quitting with `Cmd+Q`, from the menu, from the Dock or by logging out now asks the same as closing the window when something would be lost, such as an open transaction or a diagram with changes. All earlier versions ended without asking.
- On a Mac, `Cmd+N` adds in the diagram, because its keyboards have no Insert key, and `Ctrl+Tab` changes console, because macOS keeps `Cmd+Tab` for itself. Menus, help and tooltips name the keys of a Mac.
- On Linux and macOS, if the window cannot be opened, for example because of the graphics driver, a dialog now says why. Until now the app closed without a word if you had not opened it from a terminal. On Windows it already did. On Linux it needs `zenity`.
- Rejecting a change of an agent no longer refuses, without asking, the same change after you make that connection lead to another database, server or user: the "no" is only for the place that the dialog showed. If you go back to it, or only rename the connection, the "no" is still remembered. The note "Ya aprobaste este mismo cambio" and the copies that are rejected together follow the same rule. Version 0.4.0 is affected.
- When an approved change was stopped, or its connection was lost, before it was saved, a PostgreSQL server could keep its rows locked until the statement ended, up to 30 seconds. Now it lets them go in about a second, if it is version 14 or later and its system allows it. A server on Windows does not.
- The app only says "Se deshizo todo" when the database has confirmed it. If not, it says that nothing was saved and that the data may take a few seconds to be free, and the agent is told not to propose the change again until you ask for it.
- On Linux and macOS, saving, deleting or changing the group of a connection could be refused for an instant because another window was supposed to be saving it, although none was. It could only happen if the app was starting another program, such as the browser, at that very moment. Nothing was lost, and trying again worked. Versions 0.3.0 to 0.4.0 are affected.
- For the same reason, an update from the app, which is new in this version, could answer that another window was updating, for example if you cancelled it and tried again at once. It no longer does.

## [0.4.0] - 2026-12-28

### Added
- AI agents can propose changes, and DB Craft runs them only if you approve them. The new level "Escritura" is off by default, asks before it is turned on, and cannot be chosen in connections that are production, read-only or without an environment. The app shows all the SQL, the connection, the limit of rows and warnings about what deletes or changes whole tables. What you approve runs once, in one transaction: if it fails or changes more rows than announced, everything is undone, except the numbers that a sequence has already given and what a trigger does outside the database. An approval protects from the mistakes of an agent, not from other programs on your computer. See [docs/MCP.md](./docs/MCP.md#cambios-que-propone-un-agente).
- To approve a change of an agent, each line must have been on screen. The dialog says how many are left and takes you to them. It cannot prove that somebody read them.
- Rows changed in cascade, by triggers and by rules, and the ones that a `REPLACE` removes, also count for the limit of an approved change. At the end, you and the agent are told how many were not the ones of the statement. `TRUNCATE` and `DROP` have no limit of rows, and the dialog says so.
- A change whose rows cannot be counted is refused or undone. In PostgreSQL, for example, when a trigger empties a whole table; in SQLite, a `DROP TABLE` that would change rows of other tables. There is one exception, which needs a superuser. See [docs/MCP.md](./docs/MCP.md#qué-cuenta-para-el-máximo-de-filas).
- Before asking, the dialog names the other tables that would lose or change rows because of their foreign keys, in PostgreSQL and in SQLite. It does not foresee what triggers do. If it could not check it, for example because it took too long, the dialog and the agent are told.
- Changes of rows hidden inside something that is created, changes of tables in other servers or of the internal tables of PostgreSQL, and `setval`, are refused.
- The dialog shows the server, the encryption, the tunnel, the database and the user that will really be used, and warns if the same change is repeated or was approved a short time ago.
- The activity of the agents says how each proposed change ended: saved, rejected, expired, cancelled, failed or, if the connection was lost at the last moment, that it is not known.
- The last 500 approved changes are kept apart in the activity, so that other calls of the agents do not push them out.

### Security
- On Linux, a message with a field that the app does not know could cut it off from the accessibility service, so a screen reader stopped reading it (RUSTSEC-2026-0724). Another program of the same session would have to send it. It gave no access to your data. The parts that read XML with known flaws (RUSTSEC-2026-0194 and 0195) are gone too: they were only used while compiling. All earlier versions are affected.

### Changed
- The interface is drawn with egui 0.38, instead of 0.31. Letters are sharper, and a little thinner in the light theme. Writing in long scripts is faster. The app takes 23.7 MB on Windows, instead of the 20.0 MB of 0.3.0, mostly because of how letters are drawn; it takes about the same memory, and starting may take a few hundredths of a second more. Everything else is meant to look and work as before: signs such as `!=` and `->` are still shown letter by letter, and nothing fades at the edges of a list.
- On Windows, the window has a shadow, which tells it apart from what is behind.
- Dragging the inside of a list with the mouse no longer moves it, only on touch screens. The wheel, the scroll bars and the keyboard work as before.

### Fixed
- Accepting a question about AI agents reading production that had been open for a while no longer gives back an access that you had taken away in another window, nor gives it to a connection that has changed. The app says why nothing was given. Versions 0.3.0 to 0.3.3 are affected.
- If another program held the local data while an agent asked for something, the activity could keep an entry that never ended for a call that did not run. Versions 0.3.0 to 0.3.3 are affected.
- If another program held the local data just when consoles saved without encryption were going to be encrypted, the app could start without your consoles, and did not save new ones until you opened it again. Now it waits. Versions 0.2.0 to 0.3.3 are affected.
- Cancelling a query can no longer stop the next one.
- If a query keeps running after you cancel it, pressing the button again now asks the server again. Until now only the first press reached it, and PostgreSQL can miss one that arrives just as the query starts.
- In a read-only PostgreSQL connection, cancelling a query at the very end no longer leaves the console unable to run anything else. Versions 0.3.1 and later are affected.
- If it is not known whether a request to cancel reached PostgreSQL, the console opens a new session instead of risking the next statement. If there was an open transaction, the app says clearly that it was lost and undone, whatever you run next.
- Cancelling while several edited rows are being saved no longer lets them all be saved: they are undone and the app says so.
- In SQLite, cancelling the saving of edited rows no longer says that they could not be undone. If it also loses the transaction you had open, which SQLite can do, the app says so.
- In SQLite, cancelling when nothing is running no longer closes a result that is only half read.
- If a diagram cannot be refreshed, the app says so until a later read ends well, for as long as the earlier version stays on screen. It is told apart from not being able to arrange the drawing.

## [0.3.3] - 2026-12-24

### Security
- An AI agent with read access could call some PostgreSQL functions that are not meant for agents, among them functions that run SQL written inside a text. The connection still refused direct writes, but what else could be reached depended on the permissions of the database user and on the extensions installed: with a superuser, an agent could read files of the server. If an extension that opens other connections is installed, writing through it cannot be ruled out. The list of functions was reviewed against PostgreSQL 17 and 19 and the extensions that come with them, and calls written after a dot are now found too. Only connections with access for agents are affected, in versions 0.3.0 to 0.3.2.

The list is a precaution, not a boundary: it does not see what a function of your own calls. Give agents a database user that can only read and is not a superuser. See [docs/MCP.md](./docs/MCP.md) and [SECURITY.md](./SECURITY.md#known-limitations).

## [0.3.2] - 2026-12-24

### Added
- The "Agentes de IA" panel also connects Antigravity and Gemini CLI. Antigravity, Antigravity IDE and their terminal program share one file, so they are one entry. An old Antigravity that uses another file is not changed: the app asks you to update it. Gemini CLI has only been checked against its documentation and source code.
- The activity of the agents shows the name of the application for Antigravity and Gemini CLI, which introduce themselves with a technical one.

## [0.3.1] - 2026-12-24

### Security
- **A connection marked as read-only could still write.** In PostgreSQL, some statements could turn the mode off for their session without the app noticing, and what came after was saved. It affects anybody who relied on that mark to run SQL written by others, or by mistake, with a database user who can write. Now PostgreSQL itself keeps every statement in a transaction that cannot go back to writing, also through an SSH tunnel. Statements that only work outside a transaction, such as `VACUUM` and `ALTER SYSTEM`, are now refused in read-only connections. All earlier versions are affected.
- In SQLite, a read-only connection to `:memory:` could change other database files, if a statement attached them. Read-only connections to a file were not affected. All earlier versions are affected.
- The warnings before deleting or changing all the rows of a table missed some statements, because the app and the database did not agree on where a comment, a text or a name ended. Now the app reads each statement with the rules of its database. Versions 0.2.0 and 0.3.0 are affected; 0.1.0 has no warnings.
- An AI agent could call some functions that it is not allowed to use, such as the ones that cancel the queries of others. It could not write. Only 0.3.0 is affected.
- PostgreSQL settings that change how a statement is read no longer go unnoticed. If a session has changed them, the app restores them and does not run the next statement: it asks you to review it.

A read-only connection is still not a security boundary: use a database user without permission to write. [SECURITY.md](./SECURITY.md#known-limitations) says what it does not stop.

### Fixed
- Pressing or dragging a scroll bar of the results grid no longer freezes the app. Versions 0.2.0 and 0.3.0 are affected.

### Changed
- PostgreSQL sessions always start with `standard_conforming_strings` on, even if the server or the role turns it off. If you have old scripts that depend on that, write their texts as `E'...'`.
- A read-only connection to `:memory:` cannot create tables, not even in memory.

## [0.3.0] - 2026-12-24

### Added
- AI agents can read the connections you choose, through a local MCP server that ships with the app. Everything is off by default, passwords are never shared and agents cannot write to your databases. Reading rows of a production connection needs its own confirmation, which is withdrawn if its user, its destination or its environment changes. See [docs/MCP.md](./docs/MCP.md) for what is guaranteed and what is not.
- The "Agentes de IA" panel sets what agents can do, connects Claude Code, Claude Desktop, Codex, Cursor and VS Code, and shows what each agent did or tried to do.
- Tables, columns, keys, indexes and enumerated types can be edited on the diagram, with undo and redo. Nothing changes in the database until you review the plan, with the SQL and the risk of each step, and accept each loss of data. Apply it or save it as a script; production and read-only connections only offer the script.
- Marking a connection as production stops the changes of a diagram that are being applied, before each step that cannot be undone. An index that PostgreSQL is already building without blocking the table is finished first. If the connection is cut, the app says what was applied, or that it is not known.
- SQL completion in consoles and in the WHERE filter of a table: tables, columns, aliases, functions, keywords, values of enumerated types, and the condition of a JOIN taken from the foreign keys. It opens while you type or with `Ctrl+Space`; turn off the first one in the SQL menu, "Sugerir al escribir". What you apply from the diagram is suggested too.
- PostgreSQL connections can go through an SSH server, with a password, a private key or the SSH agent, and without opening a local port. "Probar conexión" says which half fails.
- The first time, the app shows the whole fingerprint of the SSH server and asks before trusting it. Servers in your `known_hosts` are already trusted, and that file is never written. A server whose key has changed or is revoked is always rejected, and so is one for which DB Craft and `known_hosts` disagree. SSH passwords and passphrases are kept in the OS credential store.
- AI agents can use connections with an SSH tunnel if you already trust the server. They can neither accept a server nor be asked for a passphrase.

### Changed
- **Going back to 0.2.0 or earlier:** those versions cannot open the connections that use an SSH tunnel. They show a server name ending in `.invalid` that says so, and never connect directly. A server or password typed there for such a connection is discarded; its other changes are kept. A copy made there has no tunnel and does not work.
- The downloads have a second program, `dbcraft-mcp`, for AI agents. Keep it in the same folder as the app.
- The app takes 20.0 MB on Windows, instead of 14.5 MB. Startup and memory in use are about the same.
- A connection that is cut is shown as lost, and the next action opens it again. No statement is ever repeated.
- SQLite connections are saved with the full path of their file, and the form shows it before saving. A connection saved without it still works in the app, but agents have to wait until you save it again.
- The lines of a diagram go around the tables in their way. A table that has grown moves the one it would cover, only as far as needed; the place you gave to that table is still the one saved.
- Diagrams and suggestions share one copy of the schema in memory, so opening another diagram of a database that has not changed does not read it all again.

### Fixed
- Typing in a console with the cursor out of view brings it back into view.
- When the server goes away while it saves, consoles and cell edits say that it is not known whether the changes were saved, instead of showing it as an ordinary error.
- The window no longer freezes while the credential store of the system asks for permission, and connecting or testing a connection can be cancelled.
- Two windows can no longer change the same connection at the same time, and the app says so when a password could not be removed from the credential store.
- Statements that only read, such as `EXPLAIN`, no longer say that it is not known whether the changes were saved when the server goes away.
- When a write is done but there is no room for the rows it returns, the app says so, so that nobody repeats it.
- A `COMMIT` of a PostgreSQL transaction that had already failed says that it was undone and nothing was saved, instead of looking like a success, and a script stops there.
- When a statement of a script fails, the message says which of the previous ones were saved, which were undone and which are still pending in an open transaction.
- In a `:memory:` database, "Leer todo" no longer stops by itself when the app cancels a read of the schema of its own.
- Closing right after typing in a console a password that cannot be saved no longer loses the text without asking.
- `Enter` on a column header always selects the column. It used to sort the rows if the mouse was over the arrow.
- A question that takes the place of another one, such as closing the app while it is asking something, starts at "Cancelar". `Enter` could accept it.
- When a button takes the place of another one, such as "Detener" and "Leer más", pressing `Enter` or `Space` again no longer presses the new one.

### Security
- Every start moves to the OS credential store the passwords found inside connection URLs, not only the first one after updating. Version 0.1.0 could write them again in a database already updated.

## [0.2.0] - 2026-12-24

### Security
- **Breaking:** PostgreSQL connections to other computers are encrypted and verify the server's certificate by default. Servers without TLS, or with a certificate your system does not trust, are rejected until you change "Cifrado" in the connection. The `sslmode` of a URL is honored.
- Passwords written inside a connection URL are moved to the OS credential store. Existing connections are migrated on first start.
- Passwords in SQL statements are redacted from the query history, also when the server repeats them in its error. Entries already saved are cleaned on the first start. The history now keeps the last 5000 entries.
- Row edits run in one transaction and are rolled back unless each statement affects exactly one row.
- Queries and edits are bound to the connection they were started on, so switching connection can no longer send them to another database.
- PostgreSQL literals with backslashes, `NUMERIC` values and binary data are escaped correctly in generated SQL.
- The read-only mode can no longer be switched off from a console.
- SQLite databases are opened with `trusted_schema` off, and testing a connection never creates the file.
- Warning when a PostgreSQL connection to another computer is not encrypted or not verified.
- Updated the bundled SQLite, which was affected by CVE-2026-119375.
- With two windows open, saving, moving or opening a connection from the one with old data no longer brings back the old server, nor sends it the new password. The app says that the connection has changed, keeps what you typed and shows the rest as it is now.
- Release workflow with least privilege, actions pinned by commit and `--locked` builds.
- Saved consoles are encrypted with AES-256-GCM and a key kept in the OS credential store. Without one, they are saved unencrypted, the app says so, and text with a detected secret is not saved.

### Added
- Diagrams of the connected database: all of it, a schema, or a table and the ones related to it. Open them with the "Diagrama" button of the explorer. Search tables, move them (their places are remembered) and use the minimap. Export to SVG or Mermaid. Diagrams are read-only.
- Consoles are saved while you type and come back the next time, even after a crash. Restoring them never connects nor runs anything. `Ctrl+Shift+T` reopens the last closed one.
- Open and save `.sql` files with `Ctrl+O`, `Ctrl+S` and `Ctrl+Shift+S`, with a warning if another program changed the file.
- `:name` parameters in consoles and in table filters: the app asks for their values and shows the final SQL before running it.
- The editor finds and replaces, comments, duplicates and moves lines, closes quotes and parentheses, and formats SQL with `Ctrl+Alt+L`.
- Saved consoles whose encryption key is lost can be discarded from the SQL menu, after offering an encrypted copy.
- Large results are read by pages while you scroll, or completely with "Leer todo". PostgreSQL uses a server-side cursor that closes after 60 s without use, or 15 s on production connections.
- Sort by column and filter with a WHERE condition in table results, both applied by the server.
- Select several cells to copy them and see their count, exact sum, average, minimum and maximum.
- `Ctrl+Shift+Enter` runs the whole script; `Ctrl+Tab` and `Ctrl+Shift+Tab` switch consoles.
- Confirmation before statements that can destroy data and before discarding unsaved work.
- Keyboard navigation in the command palette and in the results grid.
- `DBCRAFT_DATA_DIR` keeps the local data in another folder, for example for a portable install.
- `scripts/measure.ps1` measures size, startup, memory and idle CPU. Results in `docs/PERFORMANCE.md`.
- Spreadsheet-safe CSV export, notifications, persistent preferences and a 10 s connection timeout.

### Changed
- `Ctrl+Enter` runs the statement under the cursor or the selection. It used to run the last statement of the script.
- Opening a table no longer stops at 100 rows.
- Results take about a fifth of the memory in our test with 1,000,000 rows. Past 256 MB they go to a private temporary file, deleted when the result or the program closes.
- Scripts over 96 KB are shown without colors so that the editor stays responsive, and undo history has a memory limit.
- The explorer filter also finds columns, and whole rows are clickable.
- New logo: a database cylinder made of two pieces held by a dovetail joint.
- The release binary takes about half the space: 14.5 MB instead of 28.9 MB on Windows.
- Text colors meet a 4.5:1 contrast ratio in both themes.

### Fixed
- Holding Ctrl+Enter no longer runs the statement again. The same goes for every other shortcut that gives an order, for a held Enter or Space in dialogs and buttons, and for double clicks on the buttons that run SQL.
- Cancelling or closing a console that waits its turn in a `:memory:` database no longer stops the diagram or the query in front.
- The app says why when its window cannot be opened on Windows, instead of closing without a word.
- A failed export no longer replaces the existing file or leaves a partial one, and neither does a power cut.
- Reading a PostgreSQL schema, exploring it or viewing a table no longer fails when another session drops objects at the same time.
- Viewing a PostgreSQL table no longer waits forever when a transaction left open has changed it: after 5 seconds the app explains why.
- The Windows release no longer opens a console window next to the app.
- `Ctrl+K` and `Ctrl+W` no longer delete text from the editor.
- Line numbers stay aligned when a long line wraps, and long file paths no longer break the layout.
- A truncated PostgreSQL result no longer delays the next statement.
- An `INSERT`, `UPDATE` or `DELETE` with `RETURNING` and more rows than fit no longer looks saved when the database rejects it at the end. In PostgreSQL the same goes for anything else that writes and returns rows.
- After PostgreSQL rejects a `COMMIT`, the app no longer says that the transaction is still open.
- `Enter` on "Cancelar" in the dialog that asks for the parameters of a query cancels it. It used to run the query.
- The Windows executable no longer needs the Microsoft Visual C++ Redistributable.

## [0.1.0] - 2026-12-23

### Added
- Multi-crate Clean/Hexagonal Rust workspace (`dbcraft-core`, `dbcraft-sqlite`, `dbcraft-postgres`, `dbcraft-storage`, `dbcraft-ui`).
- Multi-engine `DriverRegistry`, `DatabaseDriver`, `DatabaseSession`, `EngineCapabilities`, lossless `DbValue::Decimal`, and SQL statement splitter.
- Embedded SQLite driver (`rusqlite` bundled) with dedicated worker thread, lazy introspection, bounded streaming, and `InterruptHandle` cancellation.
- PostgreSQL driver (`tokio-postgres`) with OID type mapping, lossless binary `NUMERIC` decoding, `CancelToken`, `prepare()` metadata on 0-row results, and `pg_catalog` lazy introspection.
- Local SQLite persistence for connections and searchable query history (`dbcraft-storage`), storing passwords exclusively in the OS native credential store (`keyring`).
- Native `eframe`/`egui` desktop UI with Dark/Light themes, live SQL syntax highlighting with line numbers, IDE status bar, lazy object explorer, virtualized results grid, cell inspector, CSV/JSON/SQL export, Table Structure/DDL viewer, `EXPLAIN`, and inline cell editing with SQL diff preview modal.
