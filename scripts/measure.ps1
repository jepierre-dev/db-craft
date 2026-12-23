<#
.SYNOPSIS
    Measures how light DB Craft is: binary size, startup time, memory and idle CPU.

.DESCRIPTION
    Runs the release executable several times with an empty, temporary data folder, so it never
    touches your saved connections or your credential vault. Windows open and close on their own.
    Close heavy programs first and leave the mouse and the keyboard alone until it ends.

    Startup goes from launching the process to its window being visible, which happens right after
    the first frame is painted. The first launch is discarded: it only warms up the disk cache.

    Idle CPU is sampled every second. Seconds with mouse or keyboard activity are discarded,
    because moving the mouse over the window repaints it.

.EXAMPLE
    cargo build --release --locked -p dbcraft-ui
    powershell -ExecutionPolicy Bypass -File scripts/measure.ps1
#>
param(
    [string]$Exe = (Join-Path $PSScriptRoot '..\target\release\dbcraft-ui.exe'),
    [int]$StartupRuns = 15,
    [int]$IdleRuns = 3,
    [int]$SettleSeconds = 3,
    [int]$IdleSeconds = 10
)

$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path

# A build that ignores the variable would open, and maybe migrate, your real data.
$bytes = [IO.File]::ReadAllBytes($Exe)
if (-not [Text.Encoding]::GetEncoding(28591).GetString($bytes).Contains('DBCRAFT_DATA_DIR')) {
    throw 'This build does not support DBCRAFT_DATA_DIR. Rebuild it before measuring.'
}

Add-Type -TypeDefinition @'
using System;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;

public static class WindowWatcher {
    delegate bool EnumProc(IntPtr window, IntPtr param);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc callback, IntPtr param);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern int GetWindowTextLength(IntPtr window);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);
    [StructLayout(LayoutKind.Sequential)] struct LastInput { public uint Size; public uint Tick; }
    [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LastInput info);

    // Changes every time the user moves the mouse or presses a key.
    public static uint LastInputTick() {
        var info = new LastInput { Size = 8 };
        GetLastInputInfo(ref info);
        return info.Tick;
    }

    // The title tells the real window from the helper one that winit creates earlier.
    static bool HasVisibleWindow(int wanted) {
        bool found = false;
        EnumWindows((window, param) => {
            uint pid;
            GetWindowThreadProcessId(window, out pid);
            found = pid == wanted && IsWindowVisible(window) && GetWindowTextLength(window) > 0;
            return !found;
        }, IntPtr.Zero);
        return found;
    }

    // Starts the program and returns it once its window is visible.
    public static Process Launch(string exe, out double milliseconds) {
        var info = new ProcessStartInfo(exe) { UseShellExecute = false, CreateNoWindow = true };
        var clock = Stopwatch.StartNew();
        var process = Process.Start(info);
        while (!HasVisibleWindow(process.Id)) {
            if (process.HasExited) throw new Exception("The program closed before showing its window.");
            if (clock.ElapsedMilliseconds > 30000) {
                process.Kill();
                throw new Exception("The window did not appear in 30 s.");
            }
            Thread.Sleep(1);
        }
        milliseconds = clock.Elapsed.TotalMilliseconds;
        return process;
    }
}
'@

function Get-Median([double[]]$Values) {
    $sorted = @($Values | Sort-Object)
    $middle = [math]::Floor($sorted.Count / 2)
    if ($sorted.Count % 2) { return $sorted[$middle] }
    return ($sorted[$middle - 1] + $sorted[$middle]) / 2
}

function Stop-Measured($Process) {
    if (-not $Process.HasExited) { $Process.Kill() }
    $Process.WaitForExit()
}

function Format-Result([string]$Metric, [double[]]$Values, [string]$Format, [string]$Unit) {
    $stats = $Values | Measure-Object -Minimum -Maximum
    [pscustomobject]@{
        Metric  = $Metric
        Median  = (Get-Median $Values).ToString($Format, [cultureinfo]::InvariantCulture)
        Min     = $stats.Minimum.ToString($Format, [cultureinfo]::InvariantCulture)
        Max     = $stats.Maximum.ToString($Format, [cultureinfo]::InvariantCulture)
        Unit    = $Unit
        Samples = $Values.Count
    }
}

$dataDir = Join-Path ([IO.Path]::GetTempPath()) "dbcraft-measure-$([guid]::NewGuid())"
$previousDataDir = $env:DBCRAFT_DATA_DIR
$env:DBCRAFT_DATA_DIR = $dataDir
$elapsed = 0.0
try {
    Stop-Measured ([WindowWatcher]::Launch($Exe, [ref]$elapsed))

    $startup = foreach ($run in 1..$StartupRuns) {
        $process = [WindowWatcher]::Launch($Exe, [ref]$elapsed)
        $elapsed
        Stop-Measured $process
    }

    $private = @(); $workingSet = @(); $cpu = @(); $disturbed = @()
    foreach ($run in 1..$IdleRuns) {
        $process = [WindowWatcher]::Launch($Exe, [ref]$elapsed)
        try {
            Start-Sleep -Seconds $SettleSeconds
            foreach ($second in 1..$IdleSeconds) {
                $process.Refresh()
                $busyBefore = $process.TotalProcessorTime.TotalMilliseconds
                $inputBefore = [WindowWatcher]::LastInputTick()
                $clock = [Diagnostics.Stopwatch]::StartNew()
                Start-Sleep -Seconds 1
                $process.Refresh()
                $busy = $process.TotalProcessorTime.TotalMilliseconds - $busyBefore
                $load = 100 * $busy / $clock.Elapsed.TotalMilliseconds
                if ([WindowWatcher]::LastInputTick() -eq $inputBefore) { $cpu += $load }
                else { $disturbed += $load }
            }
            $private += $process.PrivateMemorySize64 / 1MB
            $workingSet += $process.WorkingSet64 / 1MB
        } finally {
            Stop-Measured $process
        }
    }
} finally {
    $env:DBCRAFT_DATA_DIR = $previousDataDir
    if (Test-Path $dataDir) { Remove-Item -Recurse -Force $dataDir }
}

Format-Result 'Binary size' @((Get-Item $Exe).Length / 1MB) '0.0' 'MB'
Format-Result 'Startup to first frame' $startup '0' 'ms'
Format-Result 'Private memory, idle' $private '0' 'MB'
Format-Result 'Working set, idle' $workingSet '0' 'MB'
if ($cpu.Count) { Format-Result 'CPU, idle (per second)' $cpu '0.0' '% of one core' }
if ($disturbed.Count) {
    Write-Warning ("{0} of {1} seconds had mouse or keyboard activity and were discarded (up to {2:0}% of one core)." -f
        $disturbed.Count, ($cpu.Count + $disturbed.Count), ($disturbed | Measure-Object -Maximum).Maximum)
}
