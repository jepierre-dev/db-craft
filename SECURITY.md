# Security Policy

## Reporting a Vulnerability

DB Craft handles database credentials and direct SQL execution, so security is a top priority.

If you discover a security vulnerability (for example, credential leakage, SQL injection in generated diffs/exports, or unsafe handling of local storage):

1. **Do NOT open a public GitHub issue.**
2. Use GitHub's **Private Vulnerability Reporting** ("Report a vulnerability" in the **Security** tab of this repository).
3. Include steps to reproduce, affected version, and potential impact.

We will acknowledge your report within 72 hours and coordinate a fix and disclosure timeline.

## Known Limitations

- PostgreSQL connections to other computers use TLS and verify the server's certificate by default, against the authorities of your system and Mozilla's list. The "Cifrar sin verificar" and "Sin cifrar" options give up part of that protection: use them only on networks you trust.
- Connections to your own computer use TLS only if the server offers it, without verifying the certificate.
- Client certificates and the `sslrootcert` URL parameter are not supported. Install private authorities in your system, or point `SSL_CERT_FILE` to them.
- The query history is stored unencrypted in the local application database. Passwords found in statements such as `ALTER ROLE ... PASSWORD` are redacted, but other data written in a query is kept as is.
- The read-only mode prevents mistakes. It is not a security boundary: use a database role without write permissions for that.
