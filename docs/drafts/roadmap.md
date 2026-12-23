# Draft: roadmap

> Not published and not agreed. It orders what the code and the documents of the project already show as missing. It has no dates on purpose. The maintainers decide what stays.

DB Craft wants to be a light, native client for people who know SQL. When a feature puts that at risk, being light wins. The scope is PostgreSQL and SQLite.

## Phase 0: a project others can trust

- Enable private vulnerability reports and choose a private contact for conduct reports.
- Require the new CI jobs (live PostgreSQL tests, licenses and advisories) before merging.
- Update egui and eframe. The current version brings a dependency with known vulnerabilities, used only while compiling on Linux.
- Decide what replaces chrono, which is no longer maintained.
- Ship the notices of every library and font inside the executable, not only those of Inter and JetBrains Mono.

**Done when** `deny.toml` has no exceptions for vulnerabilities and the security policy has nothing pending.

## Phase 1: what you see is what is stored

- PostgreSQL types that are shown wrong today: JSON with long numbers, infinite dates, intervals, network addresses and arrays.
- Exports that never lose data: long binary values and repeated column names.
- Complete structure: indexes on expressions, generated columns and foreign keys of several columns.

**Done when** a value that cannot be shown says so, and never looks like `NULL` or like a different value.

## Phase 2: daily work

- DDL of PostgreSQL tables. Today only SQLite shows it.
- Add and delete rows from the grid. Today only existing cells can be edited.
- Measure memory with large results, long sessions and many consoles.

**Done when** each new feature has its measurement in [PERFORMANCE.md](../PERFORMANCE.md).

## Phase 3: a stable version

- Signed executables for Windows and macOS. It needs paid certificates.
- Measurements on Linux and macOS.
- Accessibility: try screen readers and decide on a standard.
- Decide whether and how to translate the interface.

**Done when** the local data format and the settings are stable enough to promise not to break them.

## Not planned

- Other database engines. The architecture allows them, but none is committed.
- Teaching SQL or hiding it.
- Anything that needs a JVM, Electron or an embedded browser.
