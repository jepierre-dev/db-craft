# Borrador: publicar la v0.2.0

> No publicado. El usuario aprobó publicar la v0.2.0 cuando se integre el trabajo en curso. Subir la etiqueta publica la versión de forma automática y visible para todos: es el último paso.

## 1. Preparar la versión

- [ ] Todas las ramas previstas están integradas en `main`.
- [ ] Todos los crates tienen `publish = false`, también los que llegan de otras ramas. Sin eso, cargo-deny falla.
- [ ] `version = "0.2.0"` en `[workspace.package]` del `Cargo.toml` raíz. Los crates la heredan.
- [ ] `Cargo.lock` actualizado con `cargo update --workspace`, que solo cambia los crates propios. La publicación usa `--locked` y falla si no coincide.
- [ ] `CHANGELOG.md`: `[Unreleased]` pasa a `[0.2.0] - AAAA-MM-DD`, y se abre un `[Unreleased]` vacío. El cambio incompatible del cifrado queda el primero.
- [x] `CHANGELOG.md` dice en **Fixed** que el ejecutable de Windows ya no necesita Visual C++ Redistributable.
- [ ] `README.md`: quitar la nota sobre Visual C++ Redistributable, que solo afecta a la v0.1.0.
- [ ] `README.md`: la tabla de estado compara la v0.2.0 en lugar de la v0.1.0, y el ejemplo de PowerShell usa el nombre del archivo nuevo.
- [ ] `SECURITY.md`: el aviso sobre la 0.1.0 pide actualizar a la 0.2.0.
- [ ] `docs/PERFORMANCE.md`: medido de nuevo con `scripts/measure.ps1`. El README solo repite cifras de ese documento.

### Pendiente: cuando exista la pantalla de migraciones

El código ya está en los drivers, pero nadie puede usarlo desde la interfaz: no anunciarlo todavía. Textos para `CHANGELOG.md`, en inglés como el resto de ese archivo:

> **Added**
> - Apply schema changes in PostgreSQL and SQLite: a plan with its SQL, risk and explanation; the data is checked first; all or nothing, except for the steps marked as outside the transaction.
> - Changes made by others since the schema was imported are detected.
> - SQLite files are backed up automatically before their schema changes.
>
> **Security**
> - Production and read-only connections cannot apply schema changes, and each loss of data needs its own confirmation.

## 2. Comprobar

- [ ] `cargo fmt --all -- --check`
- [ ] `cargo clippy --locked --workspace --all-targets -- -D warnings`
- [ ] `cargo test --locked --workspace`
- [ ] CI completa en verde en el commit exacto que se va a etiquetar: formato, Clippy, pruebas en los tres sistemas, `PostgreSQL (live)` y `Licenses & Advisories`.
- [ ] Sin alertas de Dependabot abiertas, o con su motivo escrito en `deny.toml`.
- [ ] Una base local creada con la 0.1.0 se abre con la nueva versión: las conexiones siguen ahí y la contraseña de una URL ya no está en `dbcraft.sqlite`. Usar `DBCRAFT_DATA_DIR` con una copia y datos falsos.

## 3. Ensayar los paquetes

El ensayo sustituye a una versión preliminar pública. Hace lo mismo que la publicación, salvo publicar: los paquetes quedan como artefactos de la ejecución y se borran a los 3 días. En un repositorio público, cualquiera con cuenta de GitHub puede descargarlos mientras tanto.

En GitHub, **Actions → Release → Run workflow**, o bien:

```bash
gh workflow run release.yml --ref main
```

GitHub solo ofrece el botón cuando `release.yml` ya está en `main`. El ensayo nunca publica, ni siquiera eligiendo una etiqueta: el job `Publish GitHub Release` debe aparecer como omitido.

- [ ] El ensayo termina en verde en el commit exacto que se va a etiquetar.
- [ ] Leído el resumen de la ejecución: cada **NOT TESTED** queda anotado aquí y se prueba a mano o se menciona en las notas de la versión.

Qué comprueba el workflow en una máquina limpia de cada sistema:

| | Windows | Linux | macOS |
|---|---|---|---|
| Coincide con `SHA256SUMS.txt` | Sí | Sí | Sí |
| Contiene ejecutable, licencias y `CHANGELOG.md` | Sí | Sí | Sí |
| Solo necesita bibliotecas de Windows | Sí | No aplica | No aplica |
| El ejecutable arranca | Sí, si la máquina tiene OpenGL | Sí, con pantalla virtual | Sí, si la máquina tiene OpenGL |
| La ventana es visible | Sí, si la máquina tiene OpenGL | Sí | No se puede comprobar |

Lo que queda para una persona, con los paquetes del ensayo:

- [ ] Conectar con SQLite y con PostgreSQL, ejecutar una consulta, exportar el resultado y guardar una contraseña en el llavero.
- [ ] Abrir la app en un Windows recién instalado. El de la 0.1.0 podía fallar por falta de `VCRUNTIME140.dll`; ahora va incluido y el workflow rechaza un ejecutable que necesite bibliotecas ajenas a Windows.
- [ ] Ver los avisos de SmartScreen y Gatekeeper al abrir una descarga real sin firmar.
- [ ] Si falta un equipo para probar alguno, las notas de la versión lo dicen.

## 4. Publicar (solo con autorización)

```bash
git switch main && git pull --ff-only
git tag -a v0.2.0 -m "DB Craft v0.2.0"
git push origin v0.2.0
```

`release.yml` rechaza la etiqueta si no coincide con `Cargo.toml`, y repite todas las comprobaciones del ensayo antes de publicar. Mientras la versión empiece por `0.`, GitHub la marca como preliminar.

## 5. Después

- [ ] Descargar los tres paquetes y `SHA256SUMS.txt`, y comprobar que `sha256sum --check SHA256SUMS.txt` responde `OK` tres veces.
- [ ] Añadir al principio de las notas que los ejecutables no están firmados y que cambia el cifrado de PostgreSQL.
- [ ] Publicar el aviso de seguridad de abajo, cuando la 0.2.0 ya se pueda descargar.
- [ ] Añadir a las notas de la v0.1.0 un enlace al aviso. No borrar sus archivos sin decidirlo antes.

---

## Borrador del aviso de seguridad

Se crea en **Security → Advisories → New draft security advisory**. El borrador es privado hasta publicarlo.

- **Ecosistema:** otro. DB Craft no está en crates.io, así que Dependabot no avisará a nadie: por eso conviene enlazarlo desde las notas de la versión.
- **Versiones afectadas:** `= 0.1.0`. **Corregido en:** `0.2.0`.
- **Debilidades:** CWE-319 (envío sin cifrar) y CWE-312 (almacenamiento sin cifrar).
- **Gravedad:** sin decidir. Se calcula con el formulario de GitHub.
- **CVE:** si se solicita, son dos fallos independientes y es probable que haya que separarlos en dos avisos.

> ### DB Craft 0.1.0 does not encrypt PostgreSQL connections and may store a password in plain text
>
> **Impact**
>
> 1. *Unencrypted connections.* Version 0.1.0 has no TLS support. Everything exchanged with a PostgreSQL server, including queries and results, travels in clear text, and the server's identity is not verified. Someone able to observe or alter the network traffic can read or change it. Depending on the authentication method of the server, the password can be exposed too. Connections to a server on the same computer do not leave it.
> 2. *Password stored in plain text.* If a connection is saved with a URL that contains the password, such as `postgres://user:password@host/db`, the whole URL is written to the local file `dbcraft.sqlite`. Anyone who can read that file or a backup of it can read the password. Passwords typed in the password field are not affected: they go to the credential store of the operating system.
>
> SQLite connections are not affected.
>
> **Patches**
>
> Fixed in 0.2.0. Connections to other computers are encrypted and verify the server's certificate by default. The first start moves passwords found in saved URLs to the credential store and rewrites the local file.
>
> **What to do**
>
> - Update to 0.2.0 and open it once.
> - Change the password of any connection that was saved inside a URL, or used over a network you do not trust. Updating does not clean existing backups.
> - A server without TLS, or with a certificate your system does not trust, is now rejected until you choose another option in "Cifrado".
>
> **Workarounds for 0.1.0**
>
> Use it only with servers on your own computer or through an encrypted tunnel, such as SSH or a VPN. Type the password in its field, never in the URL.

No se conoce ningún caso de abuso, pero tampoco se ha investigado: no afirmarlo en el aviso.
