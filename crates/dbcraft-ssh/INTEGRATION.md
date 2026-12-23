# Cómo conectar `dbcraft-postgres` al túnel

Propuesta para la siguiente parte de la tarea 1.12. El código de
`tests/tunnel/support/postgres_client.rs` ya funciona así, y lo prueban
`tls_is_verified_against_the_real_name_also_when_cancelling` y, contra un PostgreSQL real,
`query_and_cancel_on_a_real_server`.

## Un puerto en `core`

Los adaptadores solo dependen de `core`, así que el driver no puede nombrar a `SshTunnel`. Basta
un trait en `core/ports`, que `dbcraft-ssh` implementa para `SshTunnel`:

```rust
pub trait ByteStream: AsyncRead + AsyncWrite + Send + Unpin {}

#[async_trait]
pub trait StreamConnector: Send + Sync {
    async fn open(&self, host: &str, port: u16) -> Result<Box<dyn ByteStream>, DbError>;
}
```

`core` necesitaría `tokio` sin funciones activadas, solo por esos dos traits.

## Cambios en el driver

1. Abrir la sesión recibe `Option<Arc<dyn StreamConnector>>`. Sin él, todo sigue como hoy.
2. Con él, `connect` se sustituye por tres pasos: `open(host, port)`, `make_tls_connect(host)` y
   `connect_raw(flujo, tls)`. El nombre que verifica TLS es el de la configuración, nunca
   `localhost`.
3. `connect_raw` ignora `connect_timeout`: hay que envolverlo en `tokio::time::timeout`.
4. `PostgresCancelHandle` guarda también el conector, el host y el puerto. Cancelar repite los
   pasos 1 y 2 y llama a `cancel_query_raw`.
5. La tarea de la conexión conserva el túnel hasta terminar. Si se suelta antes, PostgreSQL no
   recibe la despedida.
6. Si la URL tiene varios hosts, se prueban en orden. Con `hostaddr`, se abre esa dirección y TLS
   verifica `host`. Los sockets Unix no se admiten a través del túnel.

`required_tls` no cambia: un host que no es local sigue exigiendo TLS verificado aunque vaya por
el túnel, porque el tramo entre el servidor SSH y la base queda fuera de él. A través del túnel,
`localhost` es el propio servidor SSH, y ahí vale la regla actual para conexiones locales.

## Errores y confianza

- `DbError` necesita una variante `Ssh(SshError)`. Si se convierte a texto, la interfaz no puede
  distinguir `UnknownHost` para preguntar.
- Ante `UnknownHost`, la interfaz enseña la huella. Si el usuario acepta, llama a
  `HostKeyStore::trust` y vuelve a conectar, y la huella se comprueba de nuevo.
- `HostKeyChanged` y `HostKeyRevoked` solo se muestran, sin botón para continuar.
- `PassphraseRequired` y `WrongPassphrase` piden la frase, que se guarda con `SecretStore`.
- `dbcraft-storage` implementa `HostKeyStore`. `trust` debe fallar si ya hay otra huella.

## Un túnel por conexión

`SshTunnel` admite muchos flujos: las pestañas de una conexión pueden compartirlo con `Arc`, sin
repetir el inicio de sesión. Si `is_closed()` devuelve `true`, hay que crear otro.
