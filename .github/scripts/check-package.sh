#!/usr/bin/env bash
# Checks a release package on the system it was built for: checksum, contents and startup.
#
# Usage: check-package.sh <package.zip|package.tar.gz> <SHA256SUMS.txt>
#
# On Linux, run it inside `xvfb-run -a` if there is no screen. The app uses a temporary data
# folder, so it never touches saved connections.
# REQUIRE_WINDOW=false accepts a machine without usable graphics and says what was not tested.
set -euo pipefail

package=$1 sums=$2
name=$(basename "$package")
work=$(mktemp -d)
pid=
cleanup() {
  if [[ -n "$pid" ]]; then kill "$pid" 2>/dev/null || true; wait "$pid" 2>/dev/null || true; fi
  rm -rf "$work" 2>/dev/null || true
}
trap cleanup EXIT

fail() { echo "::error::$name: $*"; exit 1; }
report() {
  echo "$*"
  if [[ -n "${GITHUB_STEP_SUMMARY:-}" ]]; then echo "- \`$name\`: $*" >> "$GITHUB_STEP_SUMMARY"; fi
}
untested() { echo "::warning::$name: NOT TESTED: $*"; report "**NOT TESTED:** $*"; }

case "$(uname -s)" in
  Linux) os=linux ;;
  Darwin) os=macos ;;
  MINGW* | MSYS*) os=windows ;;
  *) fail "unknown system" ;;
esac

# --- Checksum ---------------------------------------------------------------------------------
if command -v sha256sum >/dev/null; then sha=(sha256sum); else sha=(shasum -a 256); fi
expected=$(awk -v name="$name" '$2 == name || $2 == "*" name { print $1 }' "$sums")
[[ "$expected" =~ ^[0-9a-f]{64}$ ]] || fail "it must appear exactly once in $(basename "$sums")"
actual=$("${sha[@]}" < "$package" | cut -d' ' -f1)
[[ "$actual" == "$expected" ]] || fail "checksum mismatch: $actual"
report "matches SHA256SUMS.txt"

# --- Contents ---------------------------------------------------------------------------------
case "$name" in
  *.zip)
    PACKAGE=$(cygpath -w "$package") TARGET=$(cygpath -w "$work/app") powershell -NoProfile -Command \
      '$ErrorActionPreference = "Stop"; Expand-Archive -LiteralPath $env:PACKAGE -DestinationPath $env:TARGET'
    app="$work/app" binary=dbcraft.exe server=dbcraft-mcp.exe
    ;;
  *.tar.gz)
    mkdir "$work/app"
    tar -xzf "$package" -C "$work/app"
    app="$work/app/${name%.tar.gz}" binary=dbcraft server=dbcraft-mcp
    ;;
  *) fail "unknown package format" ;;
esac
for file in "$binary" "$server" README.md CHANGELOG.md LICENSE-MIT LICENSE-APACHE \
  licenses/Inter-OFL.txt licenses/JetBrainsMono-OFL.txt licenses/THIRD-PARTY.txt; do
  [[ -s "$app/$file" ]] || fail "$file is missing or empty"
done
for file in "$binary" "$server"; do
  [[ -x "$app/$file" ]] || fail "$file is not executable"
done
report "contains the two executables, the licenses and the changelog"

# The programs of update-trial.sh accept an update from whoever they are told to. That script checks
# that this finds them.
for file in "$binary" "$server"; do
  code=0
  grep -aq DBCRAFT_TRIAL_FOLDER "$app/$file" || code=$?
  [[ $code != 0 ]] || fail "$file has the build option of the update trial"
  [[ $code == 1 ]] || fail "$file could not be searched"
done
report "is not a build of the update trial"

# --- Licences ---------------------------------------------------------------------------------
system=${name%.zip} system=${system%.tar.gz}
system=${system#"${system%-*-*}"-}
crates=$("$(dirname "$0")/check-notices.sh" "$app/licenses/THIRD-PARTY.txt" "$system") || fail "$crates"
report "has the licenses of the $crates crates that cargo gives for $system"

# --- Version ----------------------------------------------------------------------------------
# An installed app asks this before replacing itself, and refuses the package without an answer.
version=${name#dbcraft-v}
version=${version%-*-*}
for file in "$binary" "$server"; do
  answer=$("$app/$file" --version | tr -d '\r') || fail "$file --version ended with an error"
  [[ "$answer" == "${file%.exe} $version" ]] || fail "$file says it is '$answer', not $version"
done
report "both executables say they are $version"

if [[ $os == windows ]]; then
  for file in "$binary" "$server"; do
    dlls=$(powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$(dirname "$0")/check-dlls.ps1")" \
      -Exe "$(cygpath -w "$app/$file")" 2>&1) || fail "$file: $dlls"
    report "$file needs $dlls"
    metadata=$(powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$(dirname "$0")/check-metadata.ps1")" \
      -Exe "$(cygpath -w "$app/$file")" -Version "$version" 2>&1) || fail "$file: $metadata"
    report "$file says it is $metadata"
  done
fi

# --- MCP server -------------------------------------------------------------------------------
# It talks through its standard input, and when that closes it cancels what is left and ends: it
# stays open until the answer comes. The first start of a program that the antivirus does not know
# can take seconds. Its data folder is empty, so there is nothing to offer.
mkdir "$work/mcp"
: > "$work/mcp.log"
mcp_data=$work/mcp answers=$work/mcp.log
if [[ $os == windows ]]; then mcp_data=$(cygpath -w "$mcp_data"); fi
{
  printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"check-package","version":"1"}}}' \
    '{"jsonrpc":"2.0","method":"notifications/initialized"}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"list_connections","arguments":{}}}'
  for _ in $(seq 60); do
    if grep -q '"id":2' "$answers"; then break; fi
    sleep 1
  done
} | DBCRAFT_DATA_DIR=$mcp_data "$app/$server" > "$answers" || fail "$server ended with an error"
answer=$(<"$answers")
[[ "$answer" == *'"serverInfo"'* ]] || fail "$server did not introduce itself: $answer"
[[ "$answer" == *'"id":2'* ]] || fail "$server did not answer a call: $answer"
report "its MCP server starts, answers and ends"

# --- Startup ----------------------------------------------------------------------------------
# The app opens its database from the callback that runs once the window and its graphics
# context exist, so that file proves more than a live process.
data="$work/data" log="$work/app.log"
mkdir "$data"
DBCRAFT_DATA_DIR=$data
if [[ $os == windows ]]; then DBCRAFT_DATA_DIR=$(cygpath -w "$data"); fi
export DBCRAFT_DATA_DIR
"$app/$binary" > "$log" 2>&1 &
pid=$!

window_visible() {
  case $os in
    linux) xwininfo -root -tree 2>/dev/null | grep -q '"DB Craft"' ;;
    windows)
      powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$(dirname "$0")/check-window.ps1")" \
        -ProcessId "$(cat "/proc/$pid/winpid")" -Title "DB Craft"
      ;;
    macos) return 1 ;;
  esac
}

# Then the app shows a dialog, which has the same title and would pass for its window.
no_window() { grep -q 'No se pudo abrir la ventana' "$log"; }

started=false
for _ in $(seq 60); do
  if no_window || ! kill -0 "$pid" 2>/dev/null; then break; fi
  if [[ -s "$data/dbcraft.sqlite" ]]; then started=true; break; fi
  sleep 1
done
sleep 5

if no_window; then
  echo "--- output of the app"; cat "$log"; echo "---"
  if [[ "${REQUIRE_WINDOW:-true}" == false ]]; then
    untested "the window. The executable runs and says that this machine has no usable graphics"
    exit 0
  fi
  fail "it could not open its window"
fi
if ! kill -0 "$pid" 2>/dev/null; then
  code=0; wait "$pid" || code=$?
  pid=
  echo "--- output of the app"; cat "$log"; echo "---"
  # Once it has started, it had graphics, whatever it says.
  if [[ "${REQUIRE_WINDOW:-true}" == false && $started != true ]] &&
    grep -Eqi 'opengl|glutin|glow' "$log"; then
    untested "the window. The executable runs, but this machine has no usable OpenGL (exit code $code)"
    exit 0
  fi
  fail "it closed on its own with exit code $code"
fi
[[ $started == true ]] || { cat "$log"; fail "it did not open its window in 60 seconds"; }

if [[ $os == macos ]]; then
  report "starts, creates its graphics context and stays open"
  untested "that the window is visible: macOS does not let a script ask without permission"
elif window_visible; then
  report "starts and shows its window"
else
  cat "$log"; fail "it is running, but its window is not visible"
fi
