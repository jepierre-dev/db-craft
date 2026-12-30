# Security Policy

## Supported versions

DB Craft is in early development. Only the latest release and the `main` branch receive fixes.

## Reporting a vulnerability

DB Craft handles database credentials and runs SQL directly, so security reports come first.

If you find a vulnerability (for example, a credential leak, SQL injection in generated edits or exports, or unsafe handling of local data):

1. **Do not publish the details** in an issue, a pull request or anywhere else.
2. [Report it privately](https://github.com/jepierre-dev/db-craft/security/advisories/new) on GitHub, or choose **Report a vulnerability** in the Security tab. Only the maintainers and the people they invite can read it.
3. Include the steps to reproduce it, the affected version and the possible impact. Never include real passwords or data.

The project is maintained by volunteers and does not guarantee response times. The fix and the publication date will be agreed with you, and you will be credited if you wish.

## Known limitations

- **Version 0.1.0 does not encrypt PostgreSQL connections.** Update to the latest version. If you must stay on 0.1.0, use it only with servers on your own computer.
- PostgreSQL connections to other computers use TLS and verify the server's certificate by default, against the authorities of your system and Mozilla's list. The "Cifrar sin verificar" and "Sin cifrar" options give up part of that protection: use them only on networks you trust.
- Connections to your own computer use TLS only if the server offers it, without verifying the certificate.
- Client certificates and the `sslrootcert` URL parameter are not supported. Install private authorities in your system, or point `SSL_CERT_FILE` to them.
- The query history is stored unencrypted in the local application database. Passwords found in statements such as `ALTER ROLE ... PASSWORD`, in connection strings and in the errors that repeat them are redacted, by the same heuristic detector described below. Other data written in a query is kept as is, including values compared with or inserted into your own columns and passwords passed to functions such as `crypt('...')`.
- Open consoles are stored in the local database, encrypted with AES-256-GCM. The key is kept in the OS credential store. The connection id and tab position are not encrypted. If no credential store is available, consoles are stored unencrypted and the app warns about it; text in which a secret is detected is not saved. That detector is heuristic: it recognizes common forms, such as passwords in `CREATE ROLE` or connection URLs, and can miss others. `.sql` files saved by the user are plain text.
- Values given to `:name` parameters are not saved with the consoles, but the query history keeps the final SQL, values included.
- Results that do not fit in memory are written unencrypted to a temporary file in the local data folder. It is deleted when the result or the program closes, even if it is killed, but its content is not overwritten on disk: use disk encryption if that matters to you.
- With an SSH tunnel, the SSH server is checked against the fingerprints you accepted in DB Craft and your `known_hosts`. The tunnel protects the connection up to that server; from there to the database, the encryption chosen in the connection applies.
- AI agents have no access until you give it, and what they read is sent to the provider of their model. When they read, in PostgreSQL a function can have effects that DB Craft cannot see: give them a database user with only the permissions needed. See [docs/MCP.md](./docs/MCP.md#qué-no-se-puede-garantizar).
- Agents can propose changes only in the connections where you turn on "Escritura", and DB Craft runs a change only after you approve it in the app. The approval exists only in the memory of the app, so it cannot be forged by writing to a file or to the local database.
  - It protects from what an agent does through the MCP server, from its mistakes, and from instructions hidden in what it reads.
  - It does **not** protect from malicious software, nor from an agent that can run commands on your computer: a program of your own user can connect to the database by itself, change the local data of DB Craft, or move the mouse and press the button.
  - The app shows all the SQL, and it cannot be approved until every line has been whole on screen. That does not mean that somebody read it.
  - Invisible characters and many look-alike letters are marked, [but not all of them](./docs/MCP.md#qué-caracteres-se-marcan).
  - The app does not show what triggers, rules, functions and views do because of the SQL. The rows that they change, and the ones that change in cascade, count for the limit of rows; a change whose rows cannot be counted is refused, [with one exception](./docs/MCP.md#qué-cuenta-para-el-máximo-de-filas). Before asking, the app names the tables that foreign keys would reach, or says that it could not check them. `TRUNCATE` and `DROP` have no limit. In PostgreSQL, a trigger that writes in another server is not undone there.
  - Production connections never accept proposals, but only if they are marked as production.
  - When an approved change fails, the agent reads the message of the database engine, which can contain values of your rows.
  - If you go back to 0.3.x, agents have no access to the connections with "Escritura". It is not deleted: with 0.4.0 again, they can propose changes again, unless you chose another level or changed the connection meanwhile.
  - The proposal waits in the local database encrypted with a key that only the open app has. The history of activity keeps its SQL readable, with recognized passwords redacted.
  - Details: [docs/MCP.md](./docs/MCP.md#de-qué-protege-la-aprobación).
- The activity of agents is stored unencrypted in the local application database, with the SQL they sent and its recognized passwords redacted, but never the data returned.
- Connecting an application in the "Agentes de IA" panel edits its real settings file, after showing the change and keeping a copy next to it.
- **In 0.3.0, 0.3.1 and 0.3.2, AI agents could call some PostgreSQL functions that are not meant for them.** Update to 0.3.3 or later, and give agents a database user that can only read and is not a superuser.
- **Read-only connections could write in 0.1.0, 0.2.0 and 0.3.0.** Update to 0.3.1 or later.
- The read-only mode prevents mistakes. It is not a security boundary: use a database role without write permissions for that. The database itself refuses to change its tables, but it does not stop:
  - In PostgreSQL, what a function or an extension does outside its own transaction, such as opening another connection with `dblink`, calling another server or running a program, nor an extension that ignores the mode. If the role is allowed to, `COPY ... TO` can also write files or start programs in the server.
  - In PostgreSQL, changes that are not data of the database: temporary tables, notifications, locks, settings of the session, or cancelling the sessions of others. In version 15 and earlier, large objects can also change.
  - In SQLite, saving a copy in a new file with `VACUUM INTO`, and reading other database files with `ATTACH`.
- The confirmation before deleting or changing all the rows of a table reads the statement. It cannot see what a function, a trigger or a `DO` block does inside.
- The app asks GitHub once a day for the list of releases, unless you turn it off. It tells you before the first time, and you can change it in "Actualizaciones". GitHub sees your IP address, as any website does, and nothing else about you.
- The app only installs an update signed with a key that it has inside. There is no key yet, so it only opens the download page. What the signature does and does not protect is in [the design](./docs/design/SELF_UPDATE.md#security).
- Released binaries are not signed. See [how to verify a download](./README.md#verify-the-download).
