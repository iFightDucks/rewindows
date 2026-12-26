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

'power cut right after undo'
# Two power cuts in a row bring up Windows' recovery screen, which waits for a click
[void](Start-Clean)
Copy-Inside $Program
$cut = Invoke-WithTools {
    # Windows takes its time to write settings to the disk. This makes sure of "off", but not of "undo".
    $off = Invoke-Program off time
    Add-Type -Namespace Lab -Name Disk -MemberDefinition '[DllImport("advapi32.dll")] public static extern int RegFlushKey(Microsoft.Win32.SafeHandles.SafeRegistryHandle key);'
    $written = [Lab.Disk]::RegFlushKey([Microsoft.Win32.Registry]::LocalMachine.OpenSubKey('SYSTEM').Handle)
    $undo = Invoke-Program undo time
    # Long enough for the saved settings to be gone for good
    Start-Sleep -Seconds 8
    [pscustomobject]@{ Said = "$off | $undo"; Written = $written -eq 0; Started = (Get-CimInstance Win32_OperatingSystem).LastBootUpTime }
}
Stop-VM $Name -TurnOff -Force
Start-VM $Name
[void](Wait-Inside $cut.Started.AddSeconds(5))
Copy-Inside $Program
$after = Invoke-WithTools { [pscustomobject]@{ Start = "$((Get-Service W32Time).StartType)"; Saved = Test-Path $saved } }
Test-That 'undo is still done' ($cut.Written -and $after.Start -eq 'Manual') "$($after.Start), saved settings there: $($after.Saved), off on disk: $($cut.Written), $($cut.Said)"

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
