#!/usr/bin/env bash
# Starts a disposable PostgreSQL with TLS for tests/tls.rs and saves the authority that signs it.
#
# Usage: start-tls-postgres.sh <address> <port> <file for the CA certificate>
#
# <address> must be an IP of this machine other than 127.0.0.1: the driver only verifies
# certificates by default when the server is not local. Everything is generated inside the
# container, so no private key ever reaches the repository or the host.
# CONTAINER_CLI (docker), TLS_CONTAINER and PG_IMAGE can be overridden.
set -euo pipefail

address=$1 port=$2 ca_file=$3
cli=${CONTAINER_CLI:-docker}
name=${TLS_CONTAINER:-dbcraft-tls-pg}
image=${PG_IMAGE:-postgres:19}

"$cli" run -d --name "$name" -p "$address:$port:5432" \
  -e POSTGRES_USER=dbcraft -e POSTGRES_PASSWORD=dbcraft_test -e POSTGRES_DB=dbcraft \
  -e TLS_ADDRESS="$address" --entrypoint bash "$image" -euc '
    mkdir /tls && cd /tls
    openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=DB Craft test CA" \
      -addext "keyUsage=critical,keyCertSign" -keyout ca.key -out ca.pem
    openssl req -newkey rsa:2048 -nodes -subj "/CN=DB Craft test server" \
      -keyout server.key -out server.csr
    printf "subjectAltName=IP:%s\nbasicConstraints=CA:FALSE\n" "$TLS_ADDRESS" > server.ext
    openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 2 \
      -extfile server.ext -out server.pem
    chown postgres server.key && chmod 600 server.key
    exec docker-entrypoint.sh postgres -c ssl=on \
      -c ssl_cert_file=/tls/server.pem -c ssl_key_file=/tls/server.key
  ' >/dev/null

# Asking over TCP skips the temporary server used for initialization, which has no TCP port.
for _ in $(seq 60); do
  if "$cli" exec "$name" pg_isready -q -h 127.0.0.1 -U dbcraft; then
    "$cli" exec "$name" sh -c 'cat /tls/ca.pem' > "$ca_file"
    echo "PostgreSQL with TLS is ready at $address:$port"
    exit 0
  fi
  sleep 1
done
echo "PostgreSQL with TLS did not start:" >&2
"$cli" logs "$name" >&2
exit 1
