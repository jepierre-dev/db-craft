# DB Craft — Performance

Being light is what sets DB Craft apart, so it is measured instead of assumed.

## Baseline

Version 0.4.0, built on 2026-12-28 and measured with `scripts/measure.ps1`, on Windows 11 with an Intel Core Ultra 7 255H and 64 GB of RAM:

| Metric | Median | Range | Samples |
|---|---|---|---|
| Binary size, published `dbcraft.exe` | 26.1 MB | | 1 |
| Binary size, the build measured here | 23.7 MB | | 1 |
| Startup to first frame | 182 ms | 153–207 ms | 15 launches |
| Private memory, idle | 66 MB | 66–66 MB | 3 launches |
| Working set, idle | 100 MB | 100–100 MB | 3 launches |
| CPU, idle | 0.0% of one core | 0.0–1.6% | 25 seconds |

Startup changes from one run of the script to the next: two more gave 170 and 185 ms, and a build of the same day, a few changes earlier, 155 and 165 ms. Here 1 MB is 1,048,576 bytes.

Both sizes are of the same code and leave out `dbcraft-mcp`. The published file, the one in the Windows download of the release, has 27,408,896 bytes. GitHub Actions builds it with the MSVC toolchain and the C runtime inside (`+crt-static`), so that it needs nothing installed. The one measured here has 24,899,584 bytes and comes from the GNU toolchain (`x86_64-pc-windows-gnu`). The published one has 0.8 MB more of code, 1.3 MB more of read-only data and 0.3 MB more of function tables. How much of that is the compiler and how much the C runtime has not been measured, nor have the startup, memory and CPU of the published one.

| Earlier versions | Binary, built here | Startup | Private memory | Working set | CPU |
|---|---|---|---|---|---|
| 0.3.0 | 20.0 MB | 147 ms | 67 MB | 109 MB | 0.0% |
| 0.2.0 | 14.5 MB | 160 ms | 64 MB | 97 MB | 0.0% |

## Measuring

On Windows, from the repository root:

```powershell
cargo build --release --locked -p dbcraft-ui
powershell -ExecutionPolicy Bypass -File scripts/measure.ps1
```

It takes about a minute. The app runs with an empty temporary folder set through `DBCRAFT_DATA_DIR`, so your saved connections are never touched. Leave the mouse and the keyboard alone meanwhile.

Compare results only with others from the same computer, and repeat a surprising one before believing it.

## Full speed

About 3 s after starting, Windows moves a process without a window to its power saving mode, and the same work takes up to four times longer. The app is not affected while people use it, because it has a window, and neither is `scripts/measure.ps1`. The tests and examples that measure do not have one, so they ask Windows not to do it: call `ask_for_full_speed` first in every new one. It is in `crates/dbcraft-schema/tests/common/full_speed.rs`.

Figures taken before that change are marked with † in this document.

## Large results

Before and after reading by pages, storing rows by columns and painting only the visible cells. Measured on 2026-12-23 on the same computer, in release and at full speed, alternating both versions built with the same options. It was before version 0.4.0, which draws with a newer egui: the times per frame, here and in "Results that go to disk", have not been measured again.

| Metric | Before | After |
|---|---|---|
| Memory held by 1,000,000 rows × 10 columns | 381.0 MB | 71.6 MB |
| Reading those rows from SQLite | 0.68–0.70 s | 0.72–0.74 s |
| CPU per frame while scrolling 1,000,000 rows, median | 1.19–1.50 ms † | 0.19–0.20 ms |
| The same, 95th percentile | 1.74–2.34 ms † | 0.21–0.22 ms |
| First 1,000 of 10,000,000 rows, SQLite | 0.98–1.00 ms | 0.93–1.00 ms |
| First 1,000 of 10,000,000 rows, PostgreSQL, `SELECT` | 2.1–4.1 ms | 3.3–8.0 ms |
| The same, `WITH` query | 1,753–2,782 ms | 3.2–8.9 ms |
| The same, `SELECT` inside a transaction | 1,863–2,109 ms | 3.7–9.6 ms |

† Not repeated: it comes from an earlier session in which everything took about twice as long, or more, and it may include the slowdown explained in "Full speed". Do not divide it by the column next to it. In that session, "After" took 0.43–0.45 ms, and 0.55–0.65 ms at the 95th percentile.

Every figure is a median except memory, the total reading time and the 95th percentile. Ranges go over 3 repetitions, or 5 with PostgreSQL. SQLite and plain `SELECT` medians have 15 runs. Those of the last two rows have only 3: trust their order of magnitude, not their decimals. Before the change, one run of every three in those two rows was quick, and the others took seconds.

What they say:

- Storing rows by columns takes a fifth of the memory, and in exchange reading everything is about 5% slower.
- The first page of a plain `SELECT` already came quickly, and in PostgreSQL it now takes 1 or 2 ms more in most repetitions. What changed is that `WITH` queries and open transactions no longer make the server send every row first.
- Memory is what the program asks for to hold the rows, without the rest of the process. How much columns save depends on the data: these have a repeated status, dates, numbers and mostly unique texts.
- The frame cost covers the grid up to its triangles, without the rest of the window or the graphics card.

To repeat them:

```powershell
cargo run --release --locked -p dbcraft-sqlite --example measure_results
cargo test --release --locked -p dbcraft-ui scroll_cost -- --ignored --nocapture
# Needs DBCRAFT_TEST_PG_URL. It fills a temporary table that disappears at the end.
cargo run --release --locked -p dbcraft-postgres --example measure_first_rows
```

To compare two versions, give each one its own `CARGO_TARGET_DIR`. With a shared one, cargo can take the crates of the other version as up to date and measure the same code twice.

### Results that go to disk

6,000,000 rows × 10 columns from SQLite, read whole with "Leer todo" by the complete program without a window, at full speed. They need 432 MB, so with the limit of 256 MB the rest goes to the temporary file. Medians of 3 alternated runs, each in its own process, with the range between them:

| Metric | Everything in memory | 256 MB limit |
|---|---|---|
| Private memory of the whole process † | 516 MB | 309 MB |
| Reading every row | 5.2 s (5.2–5.3) | 5.2 s (5.2–5.3) |
| Jumping to a far row until it is visible | 0.20 ms (0.20–0.20) | 0.43 ms (0.43–0.45) |
| CPU per frame of the whole window while scrolling | 0.42 ms (0.41–0.42) | 0.42 ms (0.42–0.43) |
| Frames that waited for the disk, at 6,000 rows per second | 0 of 300 | 9 of 300 |
| Going through every row, as an export does | 0.1 s | 0.2 s |

† Not repeated: sampled in a separate, earlier run. The slowdown explained in "Full speed" changes times, not memory.

Going to disk does not make reading slower. Windows very likely answered most reads from its file cache; with little free memory, jumping will take longer.

```powershell
cargo test --release --locked -p dbcraft-ui spill_cost_on_disk -- --ignored --nocapture
cargo test --release --locked -p dbcraft-ui spill_cost_in_memory -- --ignored --nocapture
```

## Writing in the editor

Measured before version 0.4.0, which draws with a newer egui, and not repeated since.

CPU of the frame that receives a letter, in the middle of the text, without the graphics card. Medians in ms, with suggestions off and on, and the time from the letter until the list is up to date, which includes a pause of 50 ms on purpose:

| Text | Off | On | List |
|---|---|---|---|
| 2 KB | 0.4 | 0.4 | 54 |
| 28 KB | 3.5 | 3.2 | 57 |
| 90 KB | 13.3 | 12.1 | 70 |
| 284 KB | 23.6 | 20.4 | 76 |
| 1.4 MB | 139.0 | 124.6 | 183 |

One run with 16 letters per cell: the differences between off and on are noise. From 96 KB the editor drops the colors. Without that limit, a letter would take 15–18 ms with 113 KB, 19–20 ms with 142 KB and 38–39 ms with 284 KB; a frame at 60 Hz has 16.7 ms.

```powershell
cargo test --release --locked -p dbcraft-ui cost_per_letter -- --ignored --nocapture
cargo test --release --locked -p dbcraft-ui frame_times -- --ignored --nocapture
```

## What the numbers mean

- **Startup** goes from launching the process to its window being visible, right after the first frame. The executable is already in the disk cache: the first start after turning on the computer is slower and is not measured.
- **A new build starts slowly for a few minutes** where the antivirus checks unknown programs. The same program with one extra byte went from 0.2 s to more than 3 s. If startup takes over a second, wait and measure again.
- **Private memory** includes what the graphics driver reserves inside the process, so it changes between computers.
- **Idle CPU** excludes the seconds with mouse or keyboard activity, because moving the mouse over the window repaints it.

## Not measured yet

- Long sessions and many open consoles.
- Linux and macOS.
- Other database clients. Do not publish comparisons until they are measured on the same computer and with the same steps.
