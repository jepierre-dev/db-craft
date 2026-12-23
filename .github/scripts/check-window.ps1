<#
.SYNOPSIS
    Fails unless a process has a visible window with exactly this title.

.DESCRIPTION
    Looks at every window of the process. `MainWindowTitle` only looks at one, and on some desktops
    that one is a helper window without a title.
#>
param(
    [Parameter(Mandatory)][int]$ProcessId,
    [Parameter(Mandatory)][string]$Title
)
$ErrorActionPreference = 'Stop'

Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class VisibleWindows {
    delegate bool Visitor(IntPtr window, IntPtr context);
    [DllImport("user32.dll")] static extern bool EnumWindows(Visitor visitor, IntPtr context);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out int process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int GetWindowTextW(IntPtr window, StringBuilder text, int size);

    public static string[] Titles(int wanted) {
        var titles = new List<string>();
        EnumWindows((window, context) => {
            int process;
            GetWindowThreadProcessId(window, out process);
            if (process == wanted && IsWindowVisible(window)) {
                var text = new StringBuilder(256);
                GetWindowTextW(window, text, text.Capacity);
                titles.Add(text.ToString());
            }
            return true;
        }, IntPtr.Zero);
        return titles.ToArray();
    }
}
'@

$titles = @([VisibleWindows]::Titles($ProcessId))
if ($titles -cnotcontains $Title) {
    Write-Output "No visible window is called '$Title'. Visible windows of the process: $($titles.Count) [$($titles -join '; ')]"
    exit 1
}
