# Signing the Windows programs

So that Windows does not warn when DB Craft is opened. **Nothing here is requested or bought yet**, and
`release.yml` does not sign anything for Windows. Everything about other companies was read on their own
pages on 2026-12-30: see [Sources](#sources).

## In short

| Way | Does the warning go away? | Cost | For us |
|---|---|---|---|
| Microsoft Store, as MSIX | **Yes, from the first day** | Free | Possible, with work: see [below](#4-the-microsoft-store) |
| SignPath Foundation | Not at first. It names a verified publisher, and trust can pass from one version to the next | Free | We probably do not have the reputation they ask for yet |
| Certificate from an authority (OV) | The same as SignPath | 150–300 USD a year | Possible |
| Extended certificate (EV) | The same: it stopped avoiding the warning in 2024 | More than 400 USD a year | Not worth it |
| Azure Artifact Signing | The same | About 10 USD a month | Persons only in the USA and Canada |
| Nothing, as today | No. Each version starts from zero | – | – |

Microsoft gives no exact threshold: "several weeks and hundreds of clean installs". The 0.x versions
have had from 2 to 5 downloads of the Windows package each. So **a signature alone would not remove the
warning soon**; only the Store does.

## 1. SignPath Foundation: do we meet the conditions?

| Condition | Today | What is missing |
|---|---|---|
| Free licence, without commercial dual licensing, in all components | Almost: see [Licences](#licences) | Ask about two components and the C runtime |
| No proprietary code, no malware, not a hacking tool | Yes, except the C runtime of Microsoft: see [Licences](#licences) | Ask |
| Maintained, and already released in the form to be signed | Yes: 7 releases, 0.1.0 to 0.4.0 | – |
| What it does is described where it is downloaded | Yes, in the README | A line and a link in the notes of each release |
| **A verifiable reputation**, which they do not define | **Weak**: public since 2026-12-23, 1 star, one contributor, few downloads | Time, users, and somebody else writing about it |
| The team that signs maintains the project and owns the repository | Yes | – |
| Multi-factor on GitHub and on SignPath | Not visible from here | The user confirms it |
| Roles, and a person who approves each release | One person has all the roles. Nothing read forbids it | Ask, and say it openly |
| «Code signing policy» on the home and download pages | No | [The text](#6-texts-ready-to-read), and a link in the notes of each release |
| Privacy | **Not entirely**: see [Privacy](#privacy) | A decision, and the text |
| How to uninstall, if it says how to install | No | [The text](#6-texts-ready-to-read) |
| Same product name and version in all the files | Yes, after 0.4.0: see [section 3](#3-what-the-programs-say-about-themselves) | – |
| Built by a verifiable system from the public sources | Yes: GitHub machines, no cache in `release.yml` | Link the repository at SignPath |

They may refuse, and may revoke. Windows would show **SignPath Foundation** as the publisher, not DB Craft.

### Licences

Read from the packages that go into the Windows programs. DB Craft is MIT or Apache-2.0, and no component
has a commercial dual licence. `deny.toml` keeps the list of accepted ones. Most are MIT, Apache-2.0, BSD,
ISC, Zlib, BSL-1.0, 0BSD or Unicode-3.0; `option-ext` is MPL-2.0, and SQLite is in the public domain. To ask about:

- **`epaint_default_fonts`**, which comes with egui. It has Ubuntu Light, whose licence (Ubuntu font
  licence 1.0) is free but not approved by the OSI, besides Hack and egui-icons. DB Craft
  writes with Inter and JetBrains Mono, and only falls back on those for characters that they do not have.
  It could be taken out by choosing our own fallback fonts.
- **`webpki-roots`**: Mozilla's list of authorities, with a licence for data (CDLA-Permissive-2.0), not OSI either.

Inter and JetBrains Mono have the SIL Open Font License 1.1, which the OSI approves. The licences
of the crates, the fonts, SQLite and the standard library of Rust go in the package, in
`licenses/THIRD-PARTY.txt`, which `dbcraft-notices` makes.

**The C runtime of Microsoft is not free software**, and it is inside both Windows programs, so that they
work in a clean Windows. What its terms say, read on 2026-12-30:

- The [list of the Windows SDK](https://learn.microsoft.com/en-us/legal/windows-sdk/redist) allows its static
  libraries, with the Universal C Runtime among them, "when built as part of your program".
- The [list of Visual Studio 2022](https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution)
  names the DLLs of the C++ runtime. We did not find its static libraries there, although Microsoft
  [documents linking them](https://learn.microsoft.com/en-us/cpp/windows/deployment-in-visual-cpp).
- The [licence](https://visualstudio.microsoft.com/license-terms/vs2022-ga-community/) asks that whoever receives
  the program agrees to terms that protect that code. `THIRD-PARTY.txt` says that it is of Microsoft and that our
  licence does not cover it. **Whether that is enough is not settled**, nor whether SignPath takes it as a part of the system.

**Open question, only in the Linux programs.** `wayland-protocols-plasma`, which comes with the window
library, declares MIT, but the description of the KDE protocol that it is generated from (`blur.xml`) says
LGPL-2.1-or-later. The text of that licence is in `licenses/THIRD-PARTY.txt`. We do not know whether that is
enough, nor what that licence asks of a program with code generated from such a description. It does not go
into the Windows programs, but the condition speaks of all the components.

### Privacy

The condition: software that sends user data to systems that the user has not specified has to say so in a
policy, show it while installing and let the user turn it off. The standard sentence of SignPath is that
nothing is sent "unless specifically requested by the user".

- Connections, SSH and AI agents: always requested by the user.
- **The daily check of versions is not.** GitHub sees the IP address. There is a notice before the first
  time, with a way to refuse, but silence counts as a yes: after 30 seconds in sight, the next start asks
  GitHub. So we cannot use the standard sentence as it is.

Two ways out, and **the user decides**:

1. **Ask only after «De acuerdo»** (recommended). It is a small change, it fits any reading of the condition, and the
   standard sentence becomes true. Whoever never answers does not find out about security fixes.
2. Leave it, and publish the longer text of section 6. It is honest, but they may not accept it.

## 2. How it would fit in `release.yml`

```text
validate → build → [sign-windows] → checksums → check → publish (draft) → Ed25519 by the user → published
```

1. **`build`**, on Windows, uploads `dbcraft.exe` and `dbcraft-mcp.exe` in an artifact, instead of the finished zip.
   Nothing else is signed: we have no DLL of our own nor an installer.
2. **`sign-windows`**, new. It sends that artifact to SignPath, waits for a person to approve it there, and gets both
   programs back. It checks that both signatures are valid, have a time stamp and are of the expected publisher.
   Only then does it make the zip.
3. **`checksums`** works as now, over the zip with the signed programs. **The order matters**: a signature
   changes the file, so the sums of an unsigned one would be of no use.
4. **`check`** also requires a valid signature on Windows, in `check-package.sh`.
5. **The user signs `SHA256SUMS.txt` with the Ed25519 key**, as in [SELF_UPDATE.md](./SELF_UPDATE.md). The two
   signatures do not replace each other: one is for Windows, and the other for the app, which goes on
   checking only ours. If SignPath were compromised, no installed app would accept an update.

### Who can ask for a signature

- The token of SignPath lives in a GitHub **environment**, `windows-signing`, that only accepts tags `v*`.
  It is not a secret of the repository. GitHub compares that rule with the reference of the run.
- **A pull request can never get something signed.** `release.yml` does not start with them; the reference
  of one is `refs/pull/N/merge`, which is not a tag, so the environment refuses it even if the workflow is
  changed; and GitHub does not give secrets to those from a fork. Never add `refs/pull/*` to the environment
  nor use `pull_request_target`.
- The job has the same three locks as `publish`: a pushed event, a tag, and a tag equal to the version. A
  rehearsal does not sign, and says so.
- Whoever can push a `v*` tag can ask, so a rule of the repository has to protect those tags. Then a person
  still has to approve in SignPath, comparing the commit and the version.
- Permissions: `contents: read` and `actions: read`, only in that job. It does not check out nor run any code of ours.
- The action goes pinned like the others: `SignPath/github-action-submit-signing-request`, v2 is
  `c92b958760219087e01f8d67a1669ed57afe2627`. The v3 was published on the very day this was written: let it
  settle, and read the changes before choosing.
- At SignPath: only this repository, origin verified, approval by hand, and an artifact configuration that signs
  nothing but these two files:

  ```xml
  <artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
    <parameters><parameter name="version" required="true" /></parameters>
    <zip-file>
      <pe-file path="dbcraft.exe" product-name="DB Craft" product-version="${version}"><authenticode-sign /></pe-file>
      <pe-file path="dbcraft-mcp.exe" product-name="DB Craft" product-version="${version}"><authenticode-sign /></pe-file>
    </zip-file>
  </artifact-configuration>
  ```

- **To ask them:** their policies allow *branches* (`main`, `release/*`), and nothing read says how a run of a
  tag is treated. If it is not accepted, the release would have to start from a branch.

### If SignPath does not answer

**Nothing is published**: the job fails, and there is no release, not even a draft. Nobody gets an
unsigned program by surprise. The action waits 10 minutes by default, for the service and for the
approval: the second needs hours. Later, «Re-run failed jobs» goes on from there, within the 3 days
that the artifacts last. SignPath evaluates 3 re-runs at most.

For an urgent security fix, the maintainer can turn signing off with a variable of the repository. That release
says in its notes that Windows will warn. The app would still accept it, because our own signature does not depend on SignPath.

## 3. What the programs say about themselves

Up to 0.4.0 they said nothing: no name, version, company or icon. The next version says:

| | `dbcraft.exe` | `dbcraft-mcp.exe` |
|---|---|---|
| Product | DB Craft | DB Craft |
| Description | DB Craft | DB Craft MCP server for AI agents |
| Version, of the file and the product | The one of the workspace | The same |
| Company | DB Craft Contributors, as in `LICENSE-MIT` | The same |
| Icon | `assets/branding/logo.ico`, from `logo.svg` | The same |

`build/windows_resources.rs` writes it, called from the `build.rs` of each program, without any new
crate. `check-metadata.ps1` reads it back, in `check-package.sh` for every package and in a test of
`dbcraft-mcp` for every change. The description is also the name that the Task Manager shows.

The company is only a text: it does not have to be the name in a certificate, and it is one constant to change.

## 4. The Microsoft Store

Microsoft signs the MSIX, so there is **no warning and no certificate**. The
account is free, also for a person, who proves who they are with an official document and a selfie.
Version updates are also given by the Store. What changes for us, still to be **tried with a real package**:

| | What happens in an MSIX | What to do |
|---|---|---|
| **`dbcraft-mcp.exe`, started by other programs** | It is in `C:\Program Files\WindowsApps\<name with the version>`, so the path changes with each update. Today the app writes the full path of the program in the settings of each agent | Declare an execution alias, and write the alias. Each agent has to be tried |
| **Settings of the agents** | Those of Claude Desktop and VS Code are in `AppData`. A file that did not exist is created in a private place, and **the agent would not see it** | Leave those folders out of the redirection |
| **Local data** | It is in `%LOCALAPPDATA%\dbcraft`. New files go to a private place and are deleted with the app, but those that exist are opened where they are. **With data of the zip version, the SQLite database could be in one place and its `-wal` in another**: a risk of damaging it | Leave the folder out of the redirection. Never publish without having tried both versions together |
| **SSH** | A full-trust app keeps the network and the profile, and `.ssh` is not in `AppData`. It should not change | Try `known_hosts`, a key and the agent |
| **Saved passwords** | Nothing read says it | Try that both programs read the same ones |
| **Updating itself** | The folder cannot be written. The app already knows `WindowsApps` and does not install there | It would still offer the download page: turn the check off too |

Leaving folders out needs a restricted capability, `unvirtualizedResources`, which Microsoft has to approve in the
review, and choosing them one by one only works on Windows 11. The Store also asks for a privacy policy if personal information is sent. The zip in GitHub would go on as it is, with
its warning. It would be a second package to build and check, not a replacement.

The Store also takes an `.exe` or `.msi` installer, but that one has to come signed: it does not solve anything.

## 5. macOS, only as information

The Apple Developer Program costs **99 USD a year**. With it: a «Developer ID» certificate, both programs
signed with a hardened runtime and a time stamp, and sent to Apple with `notarytool`, an automatic check that is
not a review. Then Gatekeeper finds the ticket, online or attached to the file. A ticket can be attached
to an app, a disk image or an installer, so we would want a real `.app`, not the two loose programs
of today. SignPath Foundation does not replace this.

## 6. Texts, ready to read

They are proposals. The only personal data is the public name of the GitHub account.

### For the README

If the user chooses to ask only after «De acuerdo», the paragraph marked with (1) is the right one. If not, the one with (2).
**Do not publish the first line before being accepted**: until then it is not true.

> ## Code signing policy
>
> Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).
>
> - Committers and reviewers: [@jepierre-dev](https://github.com/jepierre-dev)
> - Approvers: [@jepierre-dev](https://github.com/jepierre-dev)
>
> Only `dbcraft.exe` and `dbcraft-mcp.exe` are signed. GitHub builds them from the public sources of this
> repository, and a person approves each release.
>
> ### Privacy
>
> (1) This program will not transfer any information to other networked systems unless specifically requested by the user or the person installing or operating it.
>
> (2) DB Craft asks GitHub for the list of releases once a day. GitHub sees your IP address and nothing about your computer or your connections. A notice says so before the first time and lets you refuse, and you can turn it off at any time in "Actualizaciones". It transfers nothing else unless you request it.
>
> In both cases: DB Craft connects to the databases and SSH servers that you configure. If you connect an AI agent, what it reads is sent to the provider of its model, under the policy of that provider. GitHub has [its own privacy statement](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement).
>
> ### Uninstall
>
> In "Agentes de IA", disconnect the agents. Close the app and delete its folder. Your connections, consoles and history are in `%LOCALAPPDATA%\dbcraft`: delete it too if you do not want them. Saved passwords are in the Credential Manager of Windows.

### For the application

The form at signpath.org/apply is loaded from another service and **its questions could not be read** without
opening it in a browser. These are the answers to what the conditions ask:

| Question | Answer |
|---|---|
| Project | DB Craft |
| Repository and home page | https://github.com/jepierre-dev/db-craft |
| Downloads | https://github.com/jepierre-dev/db-craft/releases |
| Licence | MIT OR Apache-2.0. There is no commercial edition |
| Description | A light, native desktop client for PostgreSQL and SQLite, written in Rust. It has SQL consoles, results by pages, diagrams, SSH tunnels and an optional MCP server for AI agents, off by default |
| Maintainer | jepierre-dev, the only maintainer and the owner of the repository |
| What has to be signed | `dbcraft.exe` and `dbcraft-mcp.exe`, Windows x86-64, inside a zip |
| Build | GitHub Actions, on GitHub's machines: `.github/workflows/release.yml` |
| Reputation | The project is new: public since 2026-12-23, with 7 releases, changelog, security policy and tests in three systems. It has few users yet |
| Privacy | The text above, with a link |
| Name and email of the applicant | **The user writes them, only in the form** |

Questions to send with it: one person in every role, runs of a tag, Ubuntu Light, `webpki-roots` and the C runtime of Microsoft.

## What the user has to decide

1. **Which way.** Recommended: first try an MSIX for the Store, the only one that removes the warning
   at once. Ask SignPath later, when there are more users and public mentions.
2. **The daily check**: only after «De acuerdo» (recommended), or as today with the longer text.
3. The name of the company in the programs, if «DB Craft Contributors» is not right.
4. In GitHub: confirm multi-factor, and protect the `v*` tags. Both are good even without signing.
5. If SignPath accepts: create the environment and the token by themselves. Neither goes through a chat, an agent or this repository.

## And Microsoft Defender?

It is not the same as SmartScreen: a program without any detection still gives the warning for not being
known. Whoever wants to be sure of their copy can compare the package with `SHA256SUMS.txt`, and see whether
"Windows Security → Virus & threat protection → Protection history" names it. A wrong detection is told to
Microsoft in its [page for files](https://www.microsoft.com/en-us/wdsi/filesubmission), and to us in an issue.

## Sources

- SignPath: [conditions](https://signpath.org/terms), still marked as a draft; [GitHub](https://docs.signpath.io/trusted-build-systems/github);
  [origin](https://docs.signpath.io/origin-verification); [projects](https://docs.signpath.io/projects); [artifact configuration](https://docs.signpath.io/artifact-configuration/syntax).
- Microsoft: [options](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options);
  [SmartScreen](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation);
  [how MSIX apps run](https://learn.microsoft.com/en-us/windows/msix/desktop/desktop-to-uwp-behind-the-scenes);
  [leaving folders out](https://learn.microsoft.com/en-us/windows/msix/desktop/flexible-virtualization);
  [execution alias](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/desktop-to-uwp-extensions);
  [account](https://learn.microsoft.com/en-us/windows/apps/publish/partner-center/open-a-developer-account);
  [policies](https://learn.microsoft.com/en-us/windows/apps/publish/store-policies).
- Apple: [cost](https://developer.apple.com/programs/enroll/); [notarization](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution).
- GitHub: [environments](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments).
