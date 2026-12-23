# DB Craft — Performance

Being light is what sets DB Craft apart, so it is measured instead of assumed.

## Baseline

Release build of 2026-12-23, on Windows 11 with an Intel Core Ultra 7 255H and 64 GB of RAM:

| Metric | Median | Range | Samples |
|---|---|---|---|
| Binary size | 13.0 MB | | 1 |
| Startup to first frame | 160 ms | 135–170 ms | 15 launches |
| Private memory, idle | 64 MB | 64–65 MB | 3 launches |
| Working set, idle | 97 MB | 97–98 MB | 3 launches |
| CPU, idle | 0.0% of one core | 0.0–0.0% | 17 seconds |

## Measuring

On Windows, from the repository root:

```powershell
cargo build --release --locked -p dbcraft-ui
powershell -ExecutionPolicy Bypass -File scripts/measure.ps1
```

It takes about a minute. The app runs with an empty temporary folder set through `DBCRAFT_DATA_DIR`, so your saved connections are never touched. Leave the mouse and the keyboard alone meanwhile.

Compare results only with others from the same computer, and repeat a surprising one before believing it.

## Large results

Before and after reading by pages, storing rows by columns and painting only the visible cells. Measured on 2026-12-23 on the same computer, in release, alternating both versions. Clocks were lower than in the baseline above, so compare the two columns with each other and not with other tables.

| Metric | Before | After |
|---|---|---|
| Memory held by 1,000,000 rows × 10 columns | 381.0 MB | 71.6 MB |
| Reading those rows from SQLite | 1.34–1.41 s | 1.54–1.55 s |
| CPU per frame while scrolling 1,000,000 rows, median | 1.19–1.50 ms | 0.43–0.45 ms |
| The same, 95th percentile | 1.74–2.34 ms | 0.55–0.65 ms |
| First 1,000 of 10,000,000 rows, SQLite | 1.89–1.97 ms | 2.12–2.44 ms |
| First 1,000 of 10,000,000 rows, PostgreSQL, `SELECT` | 13.8 ms | 10.9–16.1 ms |
| The same, `WITH` query | 5,732 ms | 10.3–17.7 ms |
| The same, `SELECT` inside a transaction | 4,798 ms | 13.1–24.3 ms |

Every figure is a median except memory, the total reading time and the 95th percentile. Ranges are the medians of 2 or 3 repetitions; a single figure was measured once. SQLite and plain `SELECT` samples have 15 runs. The last two rows have only 3 runs each, and PostgreSQL was measured while other programs were compiling: trust their order of magnitude, not their decimals.

What they say:

- Storing rows by columns takes a fifth of the memory, and in exchange reading everything is about 10–15% slower.
- The first page of a plain `SELECT` already came quickly. What changed is that `WITH` queries and open transactions no longer make the server send every row first.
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

6,000,000 rows × 10 columns from SQLite, read whole with "Leer todo" by the complete program without a window. They need 432 MB, so with the limit of 256 MB the rest goes to the temporary file. Medians of 3 alternated runs, each in its own process, with the range between them:

| Metric | Everything in memory | 256 MB limit |
|---|---|---|
| Private memory of the whole process | 516 MB | 309 MB |
| Reading every row | 22.2 s (21.3–22.8) | 19.5 s (18.7–34.3) |
| Jumping to a far row until it is visible | 1.24 ms (1.01–1.59) | 3.30 ms (2.45–3.43) |
| CPU per frame of the whole window while scrolling | 1.56 ms (1.47–1.70) | 1.47 ms (1.45–1.50) |
| Frames that waited for the disk, at 6,000 rows per second | 0 of 300 | 9 of 300 |
| Going through every row, as an export does | 0.8 s (0.6–1.1) | 0.9 s (0.8–1.1) |

Between 1 and 6 compilations of other programs were running meanwhile, so differences in reading time are noise: going to disk does not make it slower. Memory was sampled in a separate run. Windows very likely answered most reads from its file cache; with little free memory, jumping will take longer.

```powershell
cargo test --release --locked -p dbcraft-ui spill_cost_on_disk -- --ignored --nocapture
cargo test --release --locked -p dbcraft-ui spill_cost_in_memory -- --ignored --nocapture
```

## What the numbers mean

- **Startup** goes from launching the process to its window being visible, right after the first frame. The executable is already in the disk cache: the first start after turning on the computer is slower and is not measured.
- **A new build starts slowly for a few minutes** where the antivirus checks unknown programs. The same program with one extra byte went from 0.2 s to more than 3 s. If startup takes over a second, wait and measure again.
- **Private memory** includes what the graphics driver reserves inside the process, so it changes between computers.
- **Idle CPU** excludes the seconds with mouse or keyboard activity, because moving the mouse over the window repaints it.

## Not measured yet

- Long sessions and many open consoles.
- Startup, idle memory and idle CPU again after the changes in large results. The binary went from 28.9 to 29.4 MB.
- Linux and macOS.
- Other database clients. Do not publish comparisons until they are measured on the same computer and with the same steps.
