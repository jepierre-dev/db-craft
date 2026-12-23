<#
.SYNOPSIS
    Fails if a 64-bit executable needs a DLL that Windows 10 and later do not include.

.DESCRIPTION
    Reads the import tables of the file. Looking for the DLL in this computer would prove nothing:
    build machines have the Visual C++ runtime installed and a clean Windows may not.
#>
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'

# Part of Windows. Add a name only after confirming that Windows itself installs it.
$system = @(
    'advapi32', 'bcrypt', 'bcryptprimitives', 'cfgmgr32', 'combase', 'comctl32', 'comdlg32',
    'crypt32', 'cryptbase', 'dbghelp', 'dwmapi', 'gdi32', 'imm32', 'iphlpapi', 'kernel32',
    'msvcrt', 'ncrypt', 'ntdll', 'ole32', 'oleaut32', 'opengl32', 'powrprof', 'propsys', 'rpcrt4',
    'secur32', 'setupapi', 'shcore', 'shell32', 'shlwapi', 'ucrtbase', 'uiautomationcore',
    'user32', 'userenv', 'uxtheme', 'version', 'winmm', 'ws2_32'
)

$bytes = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $Exe).Path)
function Read-UInt32([long]$At) { [BitConverter]::ToUInt32($bytes, $At) }
function Read-UInt16([long]$At) { [BitConverter]::ToUInt16($bytes, $At) }

$pe = Read-UInt32 0x3C
if ((Read-UInt32 $pe) -ne 0x4550) { throw 'It is not a Windows executable.' }
$optional = $pe + 24
if ((Read-UInt16 $optional) -ne 0x20B) { throw 'It is not a 64-bit executable.' }
$firstSection = $optional + (Read-UInt16 ($pe + 20))
$sectionCount = Read-UInt16 ($pe + 6)

# Turns an address in memory into a position in the file.
function Get-FileOffset([long]$Address) {
    for ($i = 0; $i -lt $sectionCount; $i++) {
        $section = $firstSection + 40 * $i
        $start = Read-UInt32 ($section + 12)
        if ($Address -ge $start -and $Address -lt $start + (Read-UInt32 ($section + 16))) {
            return $Address - $start + (Read-UInt32 ($section + 20))
        }
    }
    throw "Address $Address is outside every section."
}

# Directories 1 (imports) and 13 (delayed imports): size of an entry and where its name is.
$names = foreach ($table in @(@(1, 20, 12), @(13, 32, 4))) {
    $address = Read-UInt32 ($optional + 112 + 8 * $table[0])
    if ($address -eq 0) { continue }
    for ($entry = Get-FileOffset $address; ($name = Read-UInt32 ($entry + $table[2])) -ne 0; $entry += $table[1]) {
        $from = Get-FileOffset $name
        [Text.Encoding]::ASCII.GetString($bytes, $from, [Array]::IndexOf($bytes, [byte]0, [int]$from) - $from).ToLowerInvariant()
    }
}
$names = @($names | Sort-Object -Unique)
if ($names -notcontains 'kernel32.dll') { throw 'The import table could not be read.' }

$foreign = @($names | Where-Object {
        $_ -notmatch '^api-ms-win-(core|crt)-[a-z0-9-]+\.dll$' -and $system -notcontains ($_ -replace '\.dll$', '')
    })
if ($foreign.Count) {
    Write-Output "Not part of Windows: $($foreign -join ', ')"
    exit 1
}
Write-Output "$($names.Count) DLLs, all part of Windows"
