# Security Policy

## Supported versions

DB Craft is in early development. Only the latest release and the `main` branch receive fixes.

## Reporting a vulnerability

DB Craft handles database credentials and runs SQL directly, so security reports come first.

If you find a vulnerability (for example, a credential leak, SQL injection in generated edits or exports, or unsafe handling of local data):

1. **Do not publish the details** in an issue, a pull request or anywhere else.
2. Open the [Security tab](https://github.com/jepierre-dev/db-craft/security) and choose **Report a vulnerability**. Only the maintainers can read it.
3. Include the steps to reproduce it, the affected version and the possible impact. Never include real passwords or data.

> **Pending:** on 2026-12-23 private reporting was not enabled yet in this repository. If you do not see the button, open an issue with the **Request a private security channel** form, without any detail of the problem, and wait for the maintainers to enable one.

The project is maintained by volunteers and does not guarantee response times. The fix and the publication date will be agreed with you, and you will be credited if you wish.

## Known limitations

- **Version 0.1.0 does not encrypt PostgreSQL connections.** Encryption is in `main` and will be part of the next release. Use 0.1.0 only with servers on your own computer.
- PostgreSQL connections to other computers use TLS and verify the server's certificate by default, against the authorities of your system and Mozilla's list. The "Cifrar sin verificar" and "Sin cifrar" options give up part of that protection: use them only on networks you trust.
- Connections to your own computer use TLS only if the server offers it, without verifying the certificate.
- Client certificates and the `sslrootcert` URL parameter are not supported. Install private authorities in your system, or point `SSL_CERT_FILE` to them.
- The query history is stored unencrypted in the local application database. Passwords found in statements such as `ALTER ROLE ... PASSWORD` are redacted, but other data written in a query is kept as is.
- The read-only mode prevents mistakes. It is not a security boundary: use a database role without write permissions for that.
- Released binaries are not signed. See [how to verify a download](./README.md#verify-the-download).
