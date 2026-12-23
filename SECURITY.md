# Security Policy

## Reporting a Vulnerability

DB Craft handles database credentials and direct SQL execution, so security is a top priority.

If you discover a security vulnerability (for example, credential leakage, SQL injection in generated diffs/exports, or unsafe handling of local storage):

1. **Do NOT open a public GitHub issue.**
2. Use GitHub's **Private Vulnerability Reporting** ("Report a vulnerability" in the **Security** tab of this repository).
3. Include steps to reproduce, affected version, and potential impact.

We will acknowledge your report within 72 hours and coordinate a fix and disclosure timeline.

## Known Limitations

- PostgreSQL connections do not support TLS yet, so credentials and data travel in clear text. Use a VPN or an SSH tunnel for any server outside your own computer.
- The query history is stored unencrypted in the local application database. Passwords found in statements such as `ALTER ROLE ... PASSWORD` are redacted, but other data written in a query is kept as is.
- The read-only mode prevents mistakes. It is not a security boundary: use a database role without write permissions for that.
