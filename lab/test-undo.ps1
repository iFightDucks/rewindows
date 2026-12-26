<#
Proves "rewindows undo" inside the test machine, on Windows' real clock service:
every kind of setting comes back, also after the power is cut or the program is killed halfway.
Every run starts from the machine's saved clean state. Your own Windows is not touched.

    powershell -ExecutionPolicy Bypass -File lab\test-undo.ps1
#>
param(
    [string]$Name = 'rewindows-test',
    [string]$Folder = "C:\VMs\$Name",
    [string]$Program = "$PSScriptRoot\..\target\release\rewindows.exe",
    [string]$CleanState = 'clean',
    [int]$Kills = 60
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
. $PSScriptRoot\machine.ps1

# Runs inside. Everything Windows stores about the service, plus whether it is running.
$tools = {
    $exe = 'C:\Users\Public\rewindows.exe'
    $saved = "$env:ProgramFiles\rewindows\journal\time.txt"
    function Get-Everything {
        $file = "$env:TEMP\w32time.reg"
        reg.exe export HKLM\SYSTEM\CurrentControlSet\Services\W32Time $file /y | Out-Null
        $keep = $true
        $lines = foreach ($line in Get-Content $file) {
            # Windows rewrites these by itself: the first two are the service's own notes about the
            # time, and the last gets a new id at every start of a virtual machine.
            $own = 'Config|SecureTimeLimits|TimeProviders\\VMICTimeProvider\\Parameters\\IPC'
            if ($line -like '`[*') { $keep = $line -notmatch "\\W32Time\\($own)" }
            if ($keep) { $line }
        }
        (@($lines) + "state: $((Get-Service W32Time).Status)") -join "`n"
    }
    function Get-Difference($before, $after) {
        (Compare-Object ($before -split "`n") ($after -split "`n") | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" }) -join ' ; '
    }
    function Invoke-Program { $said = & $exe @args 2>&1 | ForEach-Object { "$_" }; "$said (exit $LASTEXITCODE)" }
}
function Invoke-WithTools([scriptblock]$command) { Invoke-Inside ([scriptblock]::Create("$tools`n$command")) }

$firstStart = Start-Clean
Copy-Inside $Program

'power cut'
$before = Invoke-WithTools { Start-Service W32Time; Get-Everything }
$cut = Invoke-WithTools { Invoke-Program off time; (Get-Service W32Time | ForEach-Object { "$($_.StartType) $($_.Status)" }) }
Test-That 'off switches the clock service off' ($cut[-1] -eq 'Disabled Stopped') ($cut -join ' | ')
Stop-VM $Name -TurnOff -Force
Start-VM $Name
[void](Wait-Inside $firstStart.AddSeconds(5))
Copy-Inside $Program
$status = Invoke-WithTools { Invoke-Program status }
Test-That 'status still knows what undo brings back' ($status -like '*Undo brings back: manual start, running*') $status
$undo = Invoke-WithTools { Invoke-Program undo time; Get-Everything }
Test-That 'undo works after the power cut' ($undo[0] -like '*(exit 0)') $undo[0]
Test-That 'everything is exactly as before' ($undo[1] -eq $before) (Invoke-Command -ScriptBlock ([scriptblock]::Create("$tools`nGet-Difference `$args[0] `$args[1]")) -ArgumentList $before, $undo[1])

'every kind of setting'
$rows = Invoke-WithTools {
    foreach ($start in 'auto', 'delayed-auto', 'demand', 'disabled') {
        foreach ($run in $true, $false) {
            if ($start -eq 'disabled' -and $run) { continue }
            sc.exe config W32Time start= $(if ($start -eq 'disabled') { 'demand' } else { $start }) | Out-Null
            if ($run) { Start-Service W32Time } else { Stop-Service W32Time }
            if ($start -eq 'disabled') { sc.exe config W32Time start= disabled | Out-Null }
            $before = Get-Everything
            $off = Invoke-Program off time
            $service = Get-Service W32Time
            $isOff = $service.StartType -eq 'Disabled' -and $service.Status -eq 'Stopped'
            $undo = Invoke-Program undo time
            [pscustomobject]@{
                What = "$start, $(if ($run) { 'running' } else { 'stopped' })"
                Off = $isOff; Said = "$off | $undo"; Left = Test-Path $saved
                Difference = Get-Difference $before (Get-Everything)
            }
        }
    }
}
foreach ($row in $rows) {
    Test-That "$($row.What): off, then exactly as before" ($row.Off -and -not $row.Left -and -not $row.Difference) "$($row.Said) | $($row.Difference)"
}
Test-That 'all seven were tried' (@($rows).Count -eq 7) @($rows).Count

"killed halfway, $Kills times"
$result = Invoke-Inside ([scriptblock]::Create("$tools`n`$kills = $Kills`n" + {
    # Starts the program and kills it after some milliseconds. True if it was still busy.
    function Stop-Halfway($action, $after) {
        $info = New-Object Diagnostics.ProcessStartInfo $exe, "$action time"
        $info.UseShellExecute = $false; $info.CreateNoWindow = $true
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $process = [Diagnostics.Process]::Start($info)
        while ($clock.Elapsed.TotalMilliseconds -lt $after -and -not $process.HasExited) { }
        $busy = -not $process.HasExited
        if ($busy) { try { $process.Kill() } catch { $busy = $false } }
        $process.WaitForExit()
        $busy
    }
    sc.exe config W32Time start= delayed-auto | Out-Null
    Start-Service W32Time
    $before = Get-Everything
    # How long each takes when left alone
    $offTime = (Measure-Command { & $exe off time }).TotalMilliseconds
    $undoTime = (Measure-Command { & $exe undo time }).TotalMilliseconds
    $random = New-Object Random 1
    $found = @{}; $cutOff = 0; $cutUndo = 0; $wrong = @()
    for ($i = 0; $i -lt $kills; $i++) {
        if (Stop-Halfway 'off' ($random.NextDouble() * $offTime)) { $cutOff++ }
        $service = Get-Service W32Time
        $place = "saved: $(Test-Path $saved), $($service.StartType), $($service.Status)"
        $found[$place] = 1 + $found[$place]
        if ($i % 2 -and (Stop-Halfway 'undo' ($random.NextDouble() * $undoTime))) { $cutUndo++ }
        $said = Invoke-Program undo time
        # A stop that was already under way may still be finishing
        $end = (Get-Date).AddSeconds(5)
        do { $difference = Get-Difference $before (Get-Everything) } while ($difference -and (Get-Date) -lt $end)
        if ($difference -or (Test-Path $saved)) {
            $wrong += "$place | $said | $difference"
            & $exe undo time | Out-Null; sc.exe config W32Time start= delayed-auto | Out-Null; Start-Service W32Time
        }
    }
    [pscustomobject]@{ CutOff = $cutOff; CutUndo = $cutUndo; Wrong = $wrong; Found = @($found.GetEnumerator() | Sort-Object Name | ForEach-Object { "$($_.Value)x $($_.Name)" }); Times = "off $([int]$offTime) ms, undo $([int]$undoTime) ms" }
}))
"  $($result.Times). Killed while busy: off $($result.CutOff) times, undo $($result.CutUndo) times"
$result.Found | ForEach-Object { "  left behind $_" }
Test-That 'undo put everything back every time' (-not $result.Wrong) ($result.Wrong -join ' || ')
Test-That 'enough of them were really cut short' ($result.CutOff -ge $Kills / 3 -and $result.CutUndo -ge 5) "$($result.CutOff) and $($result.CutUndo)"

Write-Result
