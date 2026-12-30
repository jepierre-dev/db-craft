#!/usr/bin/env bash
# Builds two versions of the programs, packages them like release.yml, and has the older one update
# itself to the newer one from a server of this computer: crates/dbcraft-update/tests/trial.rs.
#
# Usage: update-trial.sh
#
# Everything stays in target/update-trial, over a copy of the sources: neither the version of this
# folder nor any installed app changes. It opens and closes windows of DB Craft. On Linux, run it
# inside `xvfb-run -a` if there is no screen.
# BUILD=false repeats the trial with the packages of the last time.
set -euo pipefail

cd "$(dirname "$0")/../.."
root=$PWD work=$PWD/target/update-trial
source=$work/source packages=$work/packages

case "$(uname -s)" in
  Linux) target=linux-x86_64 exe= ;;
  Darwin) target=macos-aarch64 exe= ;;
  MINGW* | MSYS*) target=windows-x86_64 exe=.exe ;;
  *) echo "unknown system"; exit 1 ;;
esac
native() { if [[ -n $exe ]]; then cygpath -m "$1"; else echo "$1"; fi; }

older=$(grep -m1 '^version = ' Cargo.toml | sed -E 's/version = "([^"]+)"/\1/')
[[ $older =~ ^([0-9]+\.[0-9]+)\.([0-9]+)$ ]] || { echo "version '$older' is not X.Y.Z"; exit 1; }
newer=${BASH_REMATCH[1]}.$((BASH_REMATCH[2] + 1))
# Without this, the build option of the trial does not compile.
export DBCRAFT_BUILD_UPDATE_TRIAL=1
export CARGO_TARGET_DIR
CARGO_TARGET_DIR=$(native "$work/build")

# As release.yml does it, plus the build option of the trial.
make_package() {
  local stage=dbcraft-v$1-$target built=$work/build/release
  (cd "$source" && cargo build --locked --release -p dbcraft-ui -p dbcraft-mcp \
    --features dbcraft-ui/update-trial)
  mkdir -p "$packages/$stage/licenses"
  cp "$built/dbcraft-ui$exe" "$packages/$stage/dbcraft$exe"
  cp "$built/dbcraft-mcp$exe" "$packages/$stage/"
  cp README.md LICENSE-MIT LICENSE-APACHE CHANGELOG.md "$packages/$stage/"
  cp crates/dbcraft-ui/assets/fonts/*-OFL.txt "$packages/$stage/licenses/"
  (cd "$source" && cargo run --locked -p dbcraft-notices -- "$target" \
    "$(native "$packages/$stage/licenses/THIRD-PARTY.txt")")
  if [[ -n $exe ]]; then
    if command -v pwsh > /dev/null; then
      STAGE=$(cygpath -w "$packages/$stage") pwsh -NoProfile -Command \
        '$ErrorActionPreference = "Stop"; Compress-Archive -Path "$env:STAGE\*" -DestinationPath "$env:STAGE.zip" -Force'
    else
      # The PowerShell of Windows writes paths with backslashes, which the app refuses.
      (cd "$packages/$stage" && "$(cygpath -S)/tar.exe" -a -cf "../$stage.zip" -- *)
    fi
  else
    tar -czf "$packages/$stage.tar.gz" -C "$packages" "$stage"
  fi
}

if [[ ${BUILD:-true} == true ]]; then
  rm -rf "$source" "$packages"
  mkdir -p "$source" "$packages"
  git ls-files -z --cached --others --exclude-standard | tar --null -T - -cf - | tar -xf - -C "$source"
  make_package "$older"
  sed -i.bak "s/^version = \"$older\"/version = \"$newer\"/" "$source/Cargo.toml"
  (cd "$source" && cargo update --workspace --offline)
  make_package "$newer"
fi

if [[ -n $exe ]]; then extension=zip; else extension=tar.gz; fi
package=$packages/dbcraft-v$newer-$target.$extension

# These programs trust whoever they are told to. The check that every published package goes
# through has to reject them, and for that reason.
if command -v sha256sum > /dev/null; then sha=(sha256sum); else sha=(shasum -a 256); fi
(cd "$packages" && "${sha[@]}" "$(basename "$package")") > "$packages/SHA256SUMS.txt"
if said=$(env -u GITHUB_STEP_SUMMARY "$root/.github/scripts/check-package.sh" \
  "$package" "$packages/SHA256SUMS.txt" 2>&1); then
  echo "check-package.sh accepts a package of the trial"; exit 1
fi
[[ $said == *"has the build option of the update trial"* ]] || {
  echo "check-package.sh rejects it for another reason:"; echo "$said"; exit 1
}
echo "check-package.sh rejects the packages of the trial"

DBCRAFT_TRIAL_OLDER=$(native "$packages/dbcraft-v$older-$target")
DBCRAFT_TRIAL_NEWER=$(native "$package")
export DBCRAFT_TRIAL_OLDER DBCRAFT_TRIAL_NEWER
trial() { cargo test --locked -p dbcraft-update --test trial -- --ignored "$@"; }
# If this one does not work, the others would only wait one after another. It also says whether the
# app has a window here.
first=the_older_version_updates_itself_and_opens_the_newer_one
trial --exact "$first" --nocapture
trial --skip "$first" --test-threads "${TEST_THREADS:-2}"
