<#
Proves that the clock service puts the clock right when the test machine wakes up from hibernation.
Your own clock is not touched.

    powershell -ExecutionPolicy Bypass -File lab\test-sleep.ps1
#>
param(
    [string]$Name = 'rewindows-test',
    [string]$Folder = "C:\VMs\$Name",
    [string]$Programs = "$PSScriptRoot\..\target\release",
    [string]$CleanState = 'clean'
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
. $PSScriptRoot\machine.ps1
. $PSScriptRoot\clock.ps1

$booted = Start-Clean -Hibernation -OwnClock
Copy-Inside "$Programs\rewindows.exe"
Copy-Inside "$Programs\rw-time.exe"

'sleep'
$r = Invoke-WithClock {
    powercfg.exe /hibernate on
    $said = Invoke-Program install time
    # The rounds right after setting the clock are 15 seconds apart. Ours starts over with a clock that
    # is right, so that it would now wait five minutes.
    [void](Wait-Until { [math]::Abs((Get-ClockError)) -lt 50 } 20)
    Restart-Service rewindows-time; Start-Sleep -Seconds 5
    [pscustomobject]@{ Said = $said; Process = (Get-Process rw-time).Id; Notes = @(Get-Notes).Count; Error = Get-ClockError }
}
$timer = [Diagnostics.Stopwatch]::StartNew()
$asleep = Suspend-Inside 5
$same = [math]::Abs(((Wait-Inside) - $booted).TotalSeconds) -lt 60
$after = Invoke-WithClock {
    # Windows takes the time from a clock that counts whole seconds. By changing the speed only, up to
    # half a second would take minutes.
    [void](Wait-Until { [math]::Abs((Get-ClockError)) -lt 50 } 20)
    [pscustomobject]@{ Process = (Get-Process rw-time -ErrorAction SilentlyContinue).Id; Error = Get-ClockError; Notes = @(Get-Notes) }
}
$seconds = [int]$timer.Elapsed.TotalSeconds
$new = @($after.Notes | Select-Object -Skip $r.Notes) -join ' | '
Test-That 'installed' ($r.Said -like '*(exit 0)') $r.Said
Test-That "before going to sleep the clock is right ($($r.Error) ms off)" ($r.Error -is [double] -and [math]::Abs($r.Error) -lt 50) $r.Error
Test-That 'the machine really slept, and ours went on where it was' ($asleep -notin 'Running', 'Stopping' -and $same -and $after.Process -eq $r.Process) "$asleep, same Windows session: $same, $($r.Process), $($after.Process)"
Test-That "$seconds seconds later, awake again, it is right ($($after.Error) ms off)" ($after.Error -is [double] -and [math]::Abs($after.Error) -lt 50 -and $seconds -lt 240) "$($after.Error), $seconds seconds, $new"
"  what ours did after waking up: $(if ($new) { $new } else { 'nothing, Windows was close enough' })"

Write-Result
