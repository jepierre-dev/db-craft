<#
.SYNOPSIS
    Fails if a program does not say what it is: product, version, company, description and icon.

.DESCRIPTION
    It is what Windows shows in its properties and in the Task Manager. A signing service also reads
    it, to sign nothing but this product: see docs/design/WINDOWS_SIGNING.md.
#>
param(
    [Parameter(Mandatory)][string]$Exe,
    [Parameter(Mandatory)][string]$Version
)
$ErrorActionPreference = 'Stop'

$path = (Resolve-Path -LiteralPath $Exe).Path
$info = [Diagnostics.FileVersionInfo]::GetVersionInfo($path)
$numbers = ($Version -split '-')[0]
$wrong = @(
    if ($info.ProductName -cne 'DB Craft') { "the product is '$($info.ProductName)'" }
    if ($info.ProductVersion -cne $Version) { "the version of the product is '$($info.ProductVersion)'" }
    if ($info.FileVersion -cne $Version) { "the version of the file is '$($info.FileVersion)'" }
    $number = "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart)"
    if ($number -ne $numbers) { "the number of the version is $number" }
    if (-not $info.CompanyName) { 'there is no company' }
    if (-not $info.FileDescription) { 'there is no description' }
)

$shell = Add-Type -Namespace DbCraft -Name Shell -PassThru -MemberDefinition @'
[DllImport("shell32.dll", CharSet = CharSet.Unicode)]
public static extern uint ExtractIconExW(string file, int index, IntPtr large, IntPtr small, uint count);
'@
if ($shell::ExtractIconExW($path, -1, [IntPtr]::Zero, [IntPtr]::Zero, 0) -lt 1) { $wrong += 'there is no icon' }

if ($wrong.Count) {
    Write-Output "Not the metadata of DB Craft ${Version}: $($wrong -join ', ')"
    exit 1
}
Write-Output "$($info.FileDescription), $($info.ProductName) $($info.ProductVersion), $($info.CompanyName), with an icon"
