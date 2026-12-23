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

## What the numbers mean

- **Startup** goes from launching the process to its window being visible, right after the first frame. The executable is already in the disk cache: the first start after turning on the computer is slower and is not measured.
- **A new build starts slowly for a few minutes** where the antivirus checks unknown programs. The same program with one extra byte went from 0.2 s to more than 3 s. If startup takes over a second, wait and measure again.
- **Private memory** includes what the graphics driver reserves inside the process, so it changes between computers.
- **Idle CPU** excludes the seconds with mouse or keyboard activity, because moving the mouse over the window repaints it.

## Not measured yet

- Memory with large results loaded, long sessions and many open consoles.
- Linux and macOS.
- Other database clients. Do not publish comparisons until they are measured on the same computer and with the same steps.
