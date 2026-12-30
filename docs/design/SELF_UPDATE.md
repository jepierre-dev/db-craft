# Self-update

How DB Craft finds out that there is a newer version, and how it installs it. The code is in
`crates/dbcraft-update`; the interface is in `app/updates.rs`, `runtime/updates.rs`,
`state/updates.rs` and `views/updates.rs` of `dbcraft-ui`.

**For now, the app only announces new versions.** It installs nothing until there is a release key:
see [Before installing is enabled](#before-installing-is-enabled).

## What the user sees

- «Buscar actualizaciones» in `Ctrl+K`, and an icon at the bottom of the left bar. Both open the
  same dialog, which asks GitHub nothing by itself: that is what «Buscar ahora» is for.
- One automatic check a day at most, which can be turned off in that dialog, for all the windows. It
  says nothing unless there is something new: neither when offline nor when everything is up to date.
- **Before the first automatic check, a notice in the corner**, with «De acuerdo» and «No buscar»:

  > DB Craft buscará versiones nuevas en GitHub una vez al día. GitHub verá tu dirección IP, como
  > cualquier web, y nada más sobre ti ni tus conexiones. Puedes cambiarlo en «Actualizaciones».

  It stays until it is answered, in any window, and meanwhile nothing is asked. If nobody answers, but
  it has been in sight for 30 seconds in all, the next start goes ahead. If not, it is shown again.
  Only the time when it is painted, with the window in use, counts. Any open dialog hides it, because
  in a small window it would cover its buttons, and that time does not count either.
- If turning it on or off cannot be saved, a message says so and nothing changes.
- When there is a newer version: a notice, a mark on the icon, and in the dialog its notes with
  «Actualizar», «Saltar esta versión» and «Cerrar». A skipped version is not announced again, but
  is still there if the user asks.
- The mark is there again the next time the app opens, until this version is that one or later. Only
  the number is kept, as something to tell: installing always needs a new check.
- «Actualizar» downloads, checks and replaces the programs while the app goes on working. Then it
  offers to restart, now or later. A download goes on with the dialog closed.
- An offer does not get old: the daily check goes on, and a newer version replaces it.
- Where it cannot install, the button is «Abrir página de descarga» and the dialog says why.

## Checking

One request: `GET https://api.github.com/repos/jepierre-dev/db-craft/releases`. The user agent is
`dbcraft`, without version or system, and there is no identifier of any kind. GitHub sees what any
web server sees: the IP address and the time. Downloading a package also tells for which system.

- Drafts, tags that are not `vX.Y.Z` (so also versions with a suffix, like `0.5.0-rc.1`) and
  versions that are not newer are ignored. The highest of the rest is offered.
- The version decides, not the «Pre-release» mark of GitHub. Finished versions had it until 0.4.0 and
  do not have it any more, and the answer is the same in both cases. For the same reason it asks for
  the list and not for `/releases/latest`, which skips what has that mark.
- It runs in its own thread, which ends with the check. The automatic one waits 20 seconds after
  startup, and reads the setting again just before: another window may have turned it off. If the
  setting cannot be read, nothing is asked.
- Only a check that got an answer counts as the one of the day. Without network, if the connection is
  cut in the middle, or if the thread ends without saying anything, it tries again after an hour. If
  GitHub refuses (403, 429, 5xx) or its answer makes no sense, it waits one hour, then two, four and
  so on, up to a day, or what `Retry-After` says if it is longer. A new start does not shorten that
  wait.
- The notes are shown as plain text, without links to click: they are not signed.

## Installing

Everything happens in `.dbcraft-update`, inside the folder of the programs, because a rename is
only safe within the same disk.

1. **Take turns.** A lock file keeps two windows from updating at once. If another window already
   installed that version, there is only a restart left.
2. **Signature.** Download `SHA256SUMS.txt` and `SHA256SUMS.txt.sig`, and check them. Nothing else
   is downloaded if this fails.
3. **Package.** Download it to disk, in an hour at most. Then read it back to calculate its SHA-256,
   and compare.
4. **Extract** only `dbcraft` and `dbcraft-mcp`, always to those two names, from the same open file
   that has just been read: nobody can have put another in its place. On Windows nobody can write in
   it either. The sums that the zip and the gzip have inside are checked too.
5. **Try them.** Run both with `--version`. A program built for a newer system, blocked by the
   antivirus or of another version is found out here, with nothing replaced yet.
6. **Replace**, first `dbcraft-mcp` and then `dbcraft`.

It can be cancelled until step 6, also while a new program does not answer or the antivirus is still
looking at it: Windows does not return from starting a program until then, which takes several
seconds, so that is done apart. If it starts after all, it is stopped at once. Each attempt has a
folder of its own, `new-N`, because the files of the one before may still be in use; they are deleted
when it ends. Closing the app only
waits, up to 10 seconds, during step 6, which only takes some renames. `dbcraft-mcp` is only replaced if
it was there: whoever deleted it does not get it back. The licences and the readme of the folder
are not touched, so **they become old**: see «Known limits».

### Replacing a program in use

Windows does not let anybody overwrite a program that is running, and AI clients keep
`dbcraft-mcp` running for days. Killing it is not an option. For each program:

1. A second name (hard link) for the installed file, in `.dbcraft-update/old-N`.
2. The new file is renamed over the old name.

With the second name in place, Windows accepts step 2 even while the program runs, as Unix always
does. So **there is no moment without a program under its name**, whatever happens in between. The
path does not change, so the settings of the AI clients stay valid: they run the old version until
they start it again. Where there are no hard links (exFAT), the old file is moved away and the new
one takes its place, and there is an instant between the two.

### If something fails

- Before replacing, the temporary files are deleted and nothing else has changed.
- While replacing, the previous programs go back to their place.
- If the program is killed or the power fails, `old-N` has no `done` mark, and the next start
  decides with its `note`, written before replacing anything. It says which version was being
  installed, over which one, and the sums of each program before and after:

  | Installed programs | What is done |
  |---|---|
  | All are the new ones | Nothing: only the mark was missing |
  | Each one is the previous, the new or missing | The previous ones go back |
  | The previous one has to go back, and its copy does not have the sum of the note | Nothing goes back, and the copy stays. A message asks to install by hand. It does not stop the next update |
  | Any is something else | Nothing goes back: the user has installed another version by hand |
  | The note is not whole | Nothing goes back: nothing had been replaced yet |

  If `dbcraft` itself were missing (only possible without hard links), it is in
  `.dbcraft-update/old-N`.
- After a good update, the previous version stays in `old-N` until a program of the new version, or
  of a later one, has had its window open for 20 seconds. Other windows of the old version do not
  delete it. If the new one cannot open, closing the app and moving the two files back is enough to
  return. What is still running cannot be deleted on Windows, and goes at a later start.
- **Without a release key nothing of this folder is read or touched.** With one, only `dbcraft` and
  `dbcraft-mcp` can come out of it. If the folder or an `old-N` is a link or a junction, it is
  neither followed nor emptied.

### Restarting

Restarting is closing the app: the same questions about open transactions, running statements,
unsaved cells, texts and diagrams. If the user cancels, nothing happens and the new version waits.
There are two things that an update never interrupts, not even after asking, because it can wait: a
change of an agent that was approved and is running, and a permission of the agents that is not
written yet. The window stays, says why, and the user restarts later. Closing the app for any other
reason asks about them, as always.
The new process starts at the very end, when the consoles are already saved and everything this one
held has been let go: whatever is added to `on_exit` goes before `start_again`. If the new one cannot
start, or fails in its first half second, a message of the system says so and where the program is.

### Two versions at the same time

A new `dbcraft-mcp` and a window of the old version can live together for days, and the other way
round, because each program goes on until somebody closes it. Both use the same local database. So:

**Every change of the local database has to work with the previous version of the other program.** A
migration may add tables, and columns that can be missing or have a default value. It may not rename
or delete what the previous version reads or writes, nor change what it means: that waits for a later
version, once nothing uses it. An old program that finds a newer database has to go on working.

### When it is not possible

| Case | How it is known |
|---|---|
| No release key in the program | The list of keys is empty |
| Built with cargo, or renamed | The program is not called `dbcraft` (with any capitals on Windows), or Cargo's lock is next to it |
| Installed by a package manager | It is in a folder of Homebrew, Scoop, Chocolatey, WinGet, Nix, Snap or the Microsoft Store |
| A folder that cannot be written | Creating a file fails. It never asks for more privileges |
| A system without packages | Only Windows and Linux x86-64, and macOS arm64, have them |

## Security

What is at stake: whoever can make the app install something runs programs as the user, with their
saved connections.

### What is signed

`SHA256SUMS.txt`, with a first line that says the version:

```text
# DB Craft 0.5.0
64-hex-digits  dbcraft-v0.5.0-linux-x86_64.tar.gz
...
```

`sha256sum` and `shasum` skip that line, so the instructions of the README do not change. The file
`SHA256SUMS.txt.sig` has one Ed25519 signature per line, in hexadecimal, over the exact bytes of
the other. The app requires, in this order: a signature of a key it knows, the line with the very
version it is installing, and one single sum for the package of this system. **An old release
renamed as a new one fails**, because its signed version is another, and a version that is not
newer is never offered.

The keys are in `RELEASE_KEYS` (`crates/dbcraft-update/src/signature.rs`). Tests use their own,
which is not in the program.

### Against whom

| Attack | What stops it |
|---|---|
| Damaged or cut download | The length and the sum |
| Somebody in the network | TLS, with Mozilla's authorities and those of the system |
| A company or an antivirus that opens TLS with its own authority | The signature |
| Somebody who takes over the GitHub account, the repository or its workflow | The signature, if the key is not in GitHub |
| An old, vulnerable version published again | The signed version |
| A signed version hidden so that nobody updates | Nothing: the app says it is up to date. Same as without this feature |
| A malicious dependency or commit that gets into a release that is signed | Nothing here. Signing says who published it, not that it is good |
| Somebody who can already write in the folder of the programs | Nothing: they could replace them without us |

Other limits: only HTTPS; only `github.com`, `api.github.com` and `*.githubusercontent.com`, also
after a redirect, and five of them at most; a maximum size for each answer, each program and the
whole package. A package with absolute paths, `..`, links or repeated programs is rejected
entirely, although nothing but two fixed names could ever be written.

### The key

- **Where it lives.** Out of GitHub: in a password manager, or on a USB drive, encrypted with a
  passphrase. Signing is then one manual step per release, and that is its value: whoever controls
  the account or the workflow still cannot send an update. As a secret of GitHub Actions it would
  be automatic, but anybody able to change the workflow could sign, and it would add little to
  attestations.
- **How it is replaced.** The program accepts several keys and the `.sig` several signatures. A
  release signed with the old key brings the new one inside. For some versions both sign, and then
  the old one is removed from the list. Whoever skipped all of those sees that the signature is
  unknown, and goes to the download page.
- **If it is lost**, the installed versions do not accept another one: their users have to
  download the next release by hand, once. To avoid it, create two keys from the first day, both in
  `RELEASE_KEYS`, and keep the second one somewhere else, only for that.
- **If it is stolen**, the thief also needs to publish in the repository. Publish a version without
  that key, signed with the spare one, and a security advisory. Old versions will trust the stolen
  key until they are updated: it cannot be revoked from outside.

### Compared with GitHub attestations

`actions/attest-build-provenance` proves that a file was built by a workflow of this repository,
from a given commit, without any key to keep. They answer different questions:

| | Own signature | Attestation |
|---|---|---|
| Says | The maintainer approved this version | It was built here, from this commit |
| If the GitHub account is taken over | Holds | Does not: the attacker can build and attest |
| If the computer of the maintainer is taken over | Does not hold | Shows the build is not from the repository |
| Checked by the app | 64 bytes, offline | Needs Sigstore: certificates, a transparency log and its roots, many new crates |
| Checked by a person | `openssl` | `gh attestation verify` |

So the app uses the signature. Attestations are a good addition for people who download by hand,
and need nothing from the app.

## Resources

There is no new crate in the program that was not already in `Cargo.lock`:

| Need | Reused | Discarded |
|---|---|---|
| HTTPS | `tokio`, `tokio-rustls`, `webpki-roots` and `rustls-native-certs`, as PostgreSQL does, with an HTTP/1.1 `GET` of its own | `reqwest` and `ureq`: connection pools, proxies, cookies and several crates for four requests |
| Ed25519 and SHA-256 | `aws-lc-rs`, which already does TLS and the encryption of consoles | `ed25519-dalek` and `sha2`: they are also linked, but for SSH, and would be a second implementation to follow |
| `.zip` and `.tar.gz` | `flate2`, and a reader for the few things our packages have | `zip` and `tar`: they are made to extract anything anywhere, the opposite of what is needed |
| Versions | `semver`, without dependencies | |

Our own readers of HTTP, zip and tar are acceptable because they are not what security rests on:
an archive is only opened after its signature and its sum.

The package goes to disk as it arrives and is extracted in pieces: it is never whole in memory.

Measured on Windows (GNU, release profile): `dbcraft.exe` goes from 21,098,496 to 21,534,208 bytes,
436 KB more (2.1 %). `dbcraft-mcp.exe` does not change.

## Publishing a release

Without a key in `RELEASE_KEYS`, a tag publishes as always. With one, `release.yml` finds it and
leaves the release as a **draft**, which neither people nor the app can see. A rehearsal says in its
first job which of the two it would do. The rest is done on the computer that has the key. These steps
are for Windows with the key in Ubuntu (WSL), in `~/dbcraft-claves/principal.pem`. The key
never leaves that folder: only the checksums and their signature, which are public, go from one side to
the other.

1. Wait for the workflow of the tag to end. In PowerShell, in the folder of the repository, download the
   checksums of the draft to a new folder:

   ```powershell
   gh release download v0.5.0 --pattern SHA256SUMS.txt --dir "$HOME\dbcraft-firma\0.5.0"
   ```

2. In Ubuntu, go to the same repository, which is under `/mnt/c`, and sign. Write your Windows user
   where it says `USER`:

   ```bash
   cd /mnt/c/Users/USER/path/to/db-craft
   .github/scripts/sign-release.sh 0.5.0 /mnt/c/Users/USER/dbcraft-firma/0.5.0/SHA256SUMS.txt ~/dbcraft-claves/principal.pem
   ```

   It checks the version and the three packages, asks for the passphrase **twice**, signs and verifies.
   `Signed with the key …` has to show the first line of `RELEASE_KEYS`.
3. In PowerShell, check it with the code of the app, from a copy of the sources of that version:

   ```powershell
   $env:DBCRAFT_SIGNED_SUMS = "$HOME\dbcraft-firma\0.5.0\SHA256SUMS.txt"
   cargo test --locked -p dbcraft-update signed_by_the_maintainer -- --ignored --nocapture
   ```

   It has to say `DB Craft 0.5.0: accepted, signed with key 1` and `1 passed`. If not, do not publish.
4. Add the signature, and see which versions are already published:

   ```powershell
   gh release upload v0.5.0 "$HOME\dbcraft-firma\0.5.0\SHA256SUMS.txt.sig"
   gh release list --exclude-drafts --limit 100
   ```

5. Publish. If that list has a version **higher** than this one, write `--latest=false`: it would take
   the mark from it.

   ```powershell
   gh release edit v0.5.0 --draft=false --latest=true
   ```

   The summary of the workflow has this line too, but it was worked out when the draft was made. Another
   draft may have been published since, and nothing of ours runs at this moment to look again.

Signing says that these sums are the good ones. The builds are not reproducible yet, so today that
means trusting the workflow that made them.

Only versions with a hyphen, like `0.5.0-rc.1`, get the «Pre-release» mark. The app never offers them.

### Rehearsing a signature

Once with each key, before the first real release. The sample says version 0.0.0, which no app would
ever install, so its signature is of no use to anybody. Nothing is published.

1. In Ubuntu, write the sample and sign it. Change `USER` as before:

   ```bash
   cd /mnt/c/Users/USER/path/to/db-craft
   sample=/mnt/c/Users/USER/dbcraft-firma/ensayo
   mkdir -p "$sample"
   {
     echo "# DB Craft 0.0.0"
     for package in linux-x86_64.tar.gz macos-aarch64.tar.gz windows-x86_64.zip; do
       echo "$(echo "$package" | sha256sum | cut -d' ' -f1)  dbcraft-v0.0.0-$package"
     done
   } > "$sample/SHA256SUMS.txt"
   .github/scripts/sign-release.sh 0.0.0 "$sample/SHA256SUMS.txt" ~/dbcraft-claves/principal.pem
   ```

2. In PowerShell, in a copy of the sources that has the public lines in `RELEASE_KEYS` (until they are
   joined, the branch `feat/release-keys`):

   ```powershell
   $env:DBCRAFT_SIGNED_SUMS = "$HOME\dbcraft-firma\ensayo\SHA256SUMS.txt"
   cargo test --locked -p dbcraft-update signed_by_the_maintainer -- --ignored --nocapture
   ```

   It has to say `DB Craft 0.0.0: accepted, signed with key 1`.
3. Repeat the last line of step 1 with the file of the spare key, and then step 2. Now it has to say
   `signed with key 2`.
4. Delete the folder `dbcraft-firma\ensayo`.

If it says `BadSignature`, the public line of the app is not the one of that `.pem`.

### Creating the keys

Only the maintainer does this, on a computer they trust and never inside the repository. Twice: the
key that signs, and the spare one, with another name and kept in another place.

```bash
openssl genpkey -algorithm ed25519 -aes-256-cbc -out dbcraft-release.pem
# The public line: 64 digits. It is the only thing that anybody else needs.
openssl pkey -in dbcraft-release.pem -pubout -outform DER | tail -c 32 | od -An -v -tx1 | tr -d ' \n'
```

The two public lines go in `RELEASE_KEYS`, in `crates/dbcraft-update/src/signature.rs`, where a
comment marks the place. A test checks that they can be read and are not repeated, and another one
that `release.yml` sees the same ones. The `.pem` files and their passphrases are for nobody else: not
for the repository, nor for GitHub, nor for whoever helps with the code, person or agent.

## Before installing is enabled

**The keys are the switch.** The version that carries them installs updates in the three systems, so
they go in last, when the rest of this list is done:

1. **Run the trial of an update in the three systems**: «How it is tried», below.
2. **Create the two keys** and hand over their public lines, as above. Done on 2026-12-30. They wait in
   the branch `feat/release-keys`, which is joined when the trial has passed in the three systems.
3. **Rehearse a signature with each key**, before any release depends on them: «Rehearsing a signature».
4. **Publish that version as a signed draft.** Nobody updates to it by themselves: earlier versions do
   not know how. The first real update is the one to the next version, and if it failed, the way out is
   the download page, as today.

### How it is tried

`tests/flow.rs` runs with every other test, in the three systems, with stand-ins of a few bytes. The
trial does it with the real programs: **Actions → Update trial → Run workflow**, or
`.github/scripts/update-trial.sh` in any of the systems. It starts by hand, and when a pull request
touches the updater, its interface, how the app starts or the dependencies.

1. It builds and packages the current version as `release.yml` does, and again with the next number.
   That changes in a copy of the sources, in `target/update-trial`.
2. `crates/dbcraft-update/tests/trial.rs` copies the older one to a temporary folder, makes a key,
   signs the newer one with it and serves it on this computer in the place of GitHub.
3. It opens the older app, with data of its own. The app presses its own buttons, in its real window,
   and writes down what happens: checks, downloads, verifies, replaces both programs and starts again.
4. If the first trial, with all in order, does not work, the others are not tried. If the app ends
   without having got there, it is known in 20 seconds.

**Without graphics there is no window**, and some machines have none, such as those of GitHub for
Windows may be. The app says why, and in the trial it goes on without a window: the same frames and
the same buttons, painted nowhere. The result then has the warning «NOT TESTED: the window». Any other
build of the app tells the user in a dialog, and ends.

| Trial | What has to happen |
|---|---|
| All in order | The newer app opens, both programs say the new version and the folder is left clean |
| An agent is using `dbcraft-mcp` | Its server goes on answering, and the next one that starts is the new one |
| Signed with another key; a changed byte in the package; signed sums of an older version; a program for another system | It says why, and nothing changes |
| An older version is published | It is not offered |
| There are no usable graphics (only on Windows) | It says why, and the update is tried without a window |
| A folder without write permission | Only the download page is offered |
| The app is killed halfway through the download | Nothing has changed, and the next attempt works |
| It is killed between the two programs | The next start puts the previous one back |
| The new version is installed but does not open | The previous app says so. **Going back is not automatic here**: the trial moves the two files of `old-1`, as a user would have to |

**No published program can do this.** The address and the key come from a folder that is given to the
program, so whoever could choose it would choose whom to trust. That code only exists with the build
option `update-trial`, which is off. It does not compile either, not even with `--all-features`, unless
`DBCRAFT_BUILD_UPDATE_TRIAL` is set, as only `update-trial.sh` does; and a program that has it but is
not given a folder behaves like any other. A test checks that `release.yml` builds without options, and
`check-package.sh`, which every package goes through before being published, looks for the name of that
folder inside both programs and rejects them. The trial starts by checking that it does reject its own.

On 2026-12-30 it passed on Linux and macOS in GitHub, and on Windows in a computer of the maintainer. In
GitHub it did not pass on Windows: the app stopped before having a window. It has not been run there
again since it can go on without one.

What it does not show, and somebody has to do once by hand with a copy in a folder of their own:

- On macOS, a package downloaded with the browser, which the system puts in quarantine, and a folder
  in `/Applications`. Both in a Mac with Apple silicon.
- On Linux, a real desktop, with Wayland and with X11: the trial uses a virtual screen.
- That the consoles are as they were after «Reiniciar ahora».

## Decisions

Of the maintainer, on 2026-12-29:

1. **There will be a release key, out of GitHub, and a spare one.** The maintainer creates both and
   only hands over the public lines.
2. **The automatic check is on by default**, with its switch, and says before the first time what
   GitHub sees. There have been security fixes in almost every version. It is the first connection that
   the app makes on its own. It is one constant: `AUTOMATIC_BY_DEFAULT` in `app/updates.rs`.
3. **Finished versions do not carry the «Pre-release» mark.** It is only for the ones with a hyphen, and
   so `/releases/latest` leads to a version. The README says how mature the project is.

4. **Attestations are left for later.** They are still recommended as an addition for people who
   download by hand. They need two more permissions in `release.yml`: `id-token: write` and
   `attestations: write`.

## Known limits

- A version older than this feature cannot update itself.
- There is no support for proxies. Behind one, the check fails and the link still works.
- An update only replaces the two programs. `licenses/THIRD-PARTY.txt`, `README.md` and `CHANGELOG.md` stay
  as they were in the package that was installed by hand, and the list of licences may no longer be the
  one of the programs next to it. The right one is in the package of that version, on the download page.
- Restarting does not restore the open connections, as when opening the app any other day.
