#!/usr/bin/env bash
# Checks the THIRD-PARTY.txt of a package: that it is whole, and that its crates are the ones that
# cargo gives for that system. It asks cargo by itself instead of trusting dbcraft-notices.
#
# Usage: check-notices.sh <THIRD-PARTY.txt> <windows-x86_64|linux-x86_64|macos-aarch64>
#
# It needs cargo, and network if the crates of that system are not on this computer.
set -euo pipefail

notices=$1 system=$2
root=$(dirname "$0")/../..
fail() { echo "THIRD-PARTY.txt $*"; exit 1; }

case "$system" in
  windows-x86_64) target=x86_64-pc-windows-msvc ;;
  linux-x86_64) target=x86_64-unknown-linux-gnu ;;
  macos-aarch64) target=aarch64-apple-darwin ;;
  *) fail "is for an unknown system: $system" ;;
esac
if command -v sha256sum > /dev/null; then sha=(sha256sum); else sha=(shasum -a 256); fi
sum() { "${sha[@]}" | cut -d' ' -f1; }

[[ "$(sed -n 1p "$notices")" == "Software of others inside DB Craft for $system" ]] ||
  fail "is not for $system"
[[ "$(sed -n 2p "$notices")" == "SHA-256 of Cargo.lock: $(tr -d '\r' < "$root/Cargo.lock" | sum)" ]] ||
  fail "does not match Cargo.lock: make it again with dbcraft-notices"
[[ "$(tail -n 1 "$notices")" == "End of the notices. SHA-256 of the lines above: $(sed '$d' "$notices" | sum)" ]] ||
  fail "is cut or changed"

# Each crate is a line `name version | licence | texts`. What has to be said about it goes below,
# with spaces before.
said=$(sed -n 's/^== Crates: \([0-9]*\) ==$/\1/p' "$notices")
listed=$(sed -n '/^== Crates: /,/^== Fonts ==$/p' "$notices" | sed -n 's/^\([^ =][^ ]* [^ ]*\) | .*/\1/p' |
  LC_ALL=C sort)
count=$(grep -c . <<< "$listed" || true)
[[ $count -gt 0 && "$said" == "$count" ]] || fail "says that it has '$said' crates and lists $count"

tree=$(cargo tree --manifest-path "$root/Cargo.toml" --locked --package dbcraft-ui --package dbcraft-mcp \
  --edges normal,no-proc-macro --prefix none --format '{p}' --target "$target") ||
  fail "cannot be compared: cargo tree failed"
expected=$(sed -n 's/^\([^ ]*\) v\([^ ]*\).*/\1 \2/p' <<< "$tree" | grep -v '^dbcraft-' | LC_ALL=C sort -u)
if [[ "$listed" != "$expected" ]]; then
  diff <(echo "$expected") <(echo "$listed") | grep '^[<>]' | head -n 10 || true
  fail "does not have the crates of $system: < is missing, > is not in the programs"
fi
echo "$count"
