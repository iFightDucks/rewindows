<#
Compares file search with Windows Search on this PC: 100 searches for words from the names of your own
files. Everything Windows Search finds has to be found by ours too, except in the folders ours leaves
out, such as node_modules. It only reads, and what it prints stays here. Ours has to be running next to Windows Search first: rewindows try search

    powershell -ExecutionPolicy Bypass -File lab\compare-search.ps1
#>
param([int]$Searches = 100, [int]$Seed = (Get-Random), [switch]$OnlyWindows)
$ErrorActionPreference = 'Stop'
. $PSScriptRoot\launcher.ps1
. $launcher

if ((Get-Service WSearch).Status -ne 'Running') { throw 'Windows Search is not running, so there is nothing to compare with' }
if (-not $OnlyWindows -and -not [Launcher]::IsThere()) { throw 'Ours is not running. Start it with: rewindows try search' }

$link = New-Object System.Data.OleDb.OleDbConnection "Provider=Search.CollatorDSO;Extended Properties='Application=Windows'"
$link.Open()
function Find-WithWindows($where) {
    $command = $link.CreateCommand()
    $command.CommandText = "SELECT System.ItemPathDisplay FROM SystemIndex WHERE SCOPE='file:C:/' $where"
    $rows = $command.ExecuteReader()
    try { while ($rows.Read()) { if ($rows[0] -is [string]) { $rows[0] } } } finally { $rows.Dispose(); $command.Dispose() }
}

$known = @(Find-WithWindows '' | Where-Object { -not [Launcher]::IsLeftOut($_) })
"Windows Search knows $($known.Count) files and folders on C: that ours has to know too. Seed $Seed"
$random = New-Object Random $Seed
$words = New-Object Collections.Generic.HashSet[string]
for ($try = 0; $words.Count -lt $Searches -and $try -lt 100 * $Searches; $try++) {
    $name = Split-Path $known[$random.Next($known.Count)] -Leaf
    $parts = @([regex]::Matches($name, '\p{L}{3,}') | ForEach-Object Value)
    if ($parts.Count) { [void]$words.Add($parts[$random.Next($parts.Count)].ToLowerInvariant()) }
}

$timer = New-Object Diagnostics.Stopwatch
$theirTimes = @(); $ourTimes = @(); $theirTotal = 0; $ourTotal = 0; $missed = @()
foreach ($word in $words) {
    $timer.Restart(); $theirs = @(Find-WithWindows "AND System.FileName LIKE '%$word%'"); $theirTimes += $timer.Elapsed.TotalMilliseconds
    $theirTotal += $theirs.Count
    if ($OnlyWindows) { continue }
    $ours = New-Object Collections.Generic.HashSet[string] ([StringComparer]::OrdinalIgnoreCase)
    foreach ($path in [Launcher]::Ask($word, [uint32]::MaxValue, 1)) { [void]$ours.Add($path) }
    $ourTimes += [Launcher]::Milliseconds; $ourTotal += $ours.Count
    # Its index can be behind, and still list files that are gone
    $missed += @($theirs | Where-Object { -not $ours.Contains($_) -and -not [Launcher]::IsLeftOut($_) -and (Test-Path -LiteralPath $_) } | ForEach-Object { "$word -> $_" })
}
# Left to the end of PowerShell, this sometimes takes for ever
$link.Dispose()
[GC]::Collect()
[GC]::WaitForPendingFinalizers()
function Get-Middle($times) { '{0:n1} ms' -f @($times | Sort-Object)[[int][math]::Floor($times.Count / 2)] }
"Windows Search: $theirTotal found in $($words.Count) searches, usually $(Get-Middle $theirTimes)"
if ($OnlyWindows) { return }
"Ours:           $ourTotal found, usually $(Get-Middle $ourTimes)"
"Found by Windows Search and not by ours: $($missed.Count)"
$missed | Select-Object -First 20 | ForEach-Object { "  $_" }
if ($missed.Count) { exit 1 }
