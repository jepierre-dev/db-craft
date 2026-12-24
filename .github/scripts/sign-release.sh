#!/usr/bin/env bash
# Signs the checksums of a release, so that the installed apps accept it as an update.
#
# Usage: sign-release.sh <version> <SHA256SUMS.txt> <private-key.pem>...
#
# With several keys, it leaves a signature of each one: that is how a key is replaced. It writes
# SHA256SUMS.txt.sig next to the checksums. Keep the keys out of GitHub and of this repository: see
# docs/design/SELF_UPDATE.md. Needs OpenSSL 3 or later, which asks for the passphrase.
set -euo pipefail

if [[ $# -lt 3 ]]; then sed -n '4p' "$0" | cut -c3- >&2; exit 2; fi
version=$1 sums=$2
shift 2

fail() { echo "Error: $*" >&2; exit 1; }

# What the app will check. It is better to find out now.
[[ "$(head -n 1 "$sums")" == "# DB Craft $version" ]] || fail "$sums is not of version $version"
for package in windows-x86_64.zip linux-x86_64.tar.gz macos-aarch64.tar.gz; do
  lines=$(grep -Ec "^[0-9a-f]{64} [ *]dbcraft-v${version//./\\.}-${package//./\\.}\$" "$sums") || true
  [[ "$lines" == 1 ]] || fail "$package must appear once in $sums"
done

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for key in "$@"; do
  openssl pkey -in "$key" -pubout -out "$work/public.pem"
  openssl pkeyutl -sign -rawin -inkey "$key" -in "$sums" -out "$work/signature"
  openssl pkeyutl -verify -rawin -pubin -inkey "$work/public.pem" -in "$sums" \
    -sigfile "$work/signature" > /dev/null || fail "the signature of $key is not valid"
  [[ "$(wc -c < "$work/signature")" -eq 64 ]] || fail "$key is not an Ed25519 key"
  od -An -v -tx1 "$work/signature" | tr -d ' \n' >> "$work/signatures"
  echo >> "$work/signatures"
  echo "Signed with the key $(openssl pkey -pubin -in "$work/public.pem" -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n')"
done
cp "$work/signatures" "$sums.sig"
echo "Written: $sums.sig"
