#!/usr/bin/env bash
# Whether a version should be the «latest» release: only the highest finished one, so that a fix for
# an older branch does not take its place.
#
# Usage: is-latest.sh <version> < tags of the published releases, one per line
set -euo pipefail

highest=$({ cat; echo; echo "v$1"; } | tr -d '\r' | grep -E '^v[0-9]+\.[0-9]+\.[0-9]+$' \
  | sort -t. -k1.2,1n -k2,2n -k3,3n | tail -n 1) || true
if [[ "$highest" == "v$1" ]]; then echo true; else echo false; fi
