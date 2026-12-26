<#
Proves the safety net inside the test machine: when our clock service keeps crashing, Windows Time
comes back by itself. Your own Windows is not touched.

    powershell -ExecutionPolicy Bypass -File lab\test-fallback.ps1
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

$clockTools = [scriptblock]::Create("$clockTools`n" + {
    # Kills our service like a crash would. Returns the number of the process that was killed.
    function Stop-Ours {
        $process = Get-Process rw-time
        Stop-Process -Id $process.Id -Force
        $process.WaitForExit()
        $process.Id
    }
    # Damaged settings are never guessed at, so this makes the rescue fail. Returns the good ones.
    function Start-FailingRescue {
        $good = [IO.File]::ReadAllText($saved); [IO.File]::WriteAllText($saved, 'service=W32Time')
        for ($i = 0; $i -lt 3; $i++) { $old = Stop-Ours; if ($i -lt 2) { [void](Wait-Restart $old) } }
        [void](Wait-Until { @(Get-Notes)[-1] -like '*could not be put back*' } 20)
        $good
    }
    function Wait-Restart($old) { Wait-Until { $p = Get-Process rw-time -ErrorAction SilentlyContinue; $p -and $p.Id -ne $old } 20 }
})

[void](Start-Clean -OwnClock)
Copy-Inside "$Programs\rewindows.exe"
Copy-Inside "$Programs\rw-time.exe"

'crash three times'
$r = Invoke-WithClock {
    Stop-Service W32Time; $before = Get-Everything
    $said = Invoke-Program install time
    # Crash in the middle of a correction, when the clock runs at the wrong speed
    [void](Wait-Until { (Get-ClockError) -is [double] } 10)
    $speed = Start-Correction -400
    $first = Stop-Ours; $again1 = Wait-Restart $first
    $second = Stop-Ours; $again2 = Wait-Restart $second
    $between = "$((Get-Service rewindows-time).Status), Windows Time $((Get-Service W32Time).Status)"
    [void](Stop-Ours); $timer = [Diagnostics.Stopwatch]::StartNew()
    $back = Wait-Until { (Get-Service W32Time).Status -eq 'Running' } 30; $seconds = [math]::Round($timer.Elapsed.TotalSeconds, 1)
    [void](Wait-Until { -not (Get-Service 'rewindows-*') } 10)
    # A restart that was still planned would show up now
    Start-Sleep -Seconds 7
    $after = "$((Get-Service W32Time).StartType) $((Get-Service W32Time).Status)"
    $note = @(Get-Notes)[-1]; $status = & $exe status
    [void](Wait-Until { [math]::Abs((Get-ClockError)) -lt 50 } 60); $clockError = Get-ClockError
    Stop-Service W32Time
    [pscustomobject]@{
        Said = $said; Speed = $speed; Again = $again1 -and $again2; Between = $between; Back = $back; Seconds = $seconds; After = $after
        Note = $note; Status = $status; Error = $clockError; Difference = Get-Difference $before (Get-Everything); Left = @(Get-Leftovers) -join ', '
    }
}
Test-That 'installed' ($r.Said -like '*(exit 0)') $r.Said
Test-That "it crashes in the middle of a correction (speed $($r.Speed))" ($r.Speed -is [double] -and $r.Speed -gt 900) $r.Speed
Test-That 'after the first two crashes ours starts again' ($r.Again -and $r.Between -eq 'Running, Windows Time Stopped') $r.Between
Test-That "after the third, Windows Time is back and running within $($r.Seconds) seconds" ($r.Back) $r.After
Test-That 'and stays, with its own start mode' ($r.After -eq 'Manual Running') $r.After
Test-That 'the event log says why' ($r.Note -eq 'The Rust clock kept crashing, so it was removed. Windows Time is back.') $r.Note
Test-That 'status agrees' ($r.Status -like '*not changed: manual start, running*') $r.Status
"  the clock is $($r.Error) ms off with Windows Time in charge"
Test-That 'its settings are exactly as before' (-not $r.Difference) $r.Difference
# The rescue can't delete the program it runs from, or its name in the event log
Test-That 'only the rescue program is left' ($r.Left -eq 'C:\Program Files\rewindows\rewindows.exe, event log source') $r.Left

'undo right after a crash, while Windows is about to restart ours'
$r = Invoke-WithClock {
    $before = Get-Everything; $said = Invoke-Program install time
    $speed = Start-Correction -400
    [void](Stop-Ours); $undo = Invoke-Program undo time; $after = Get-ClockSpeed
    Start-Sleep -Seconds 8
    [pscustomobject]@{ Said = "$said | $undo"; Speed = $speed; After = $after; Difference = Get-Difference $before (Get-Everything); Left = @(Get-Leftovers) -join ', ' }
}
Test-That 'undo works' ($r.Said -like '*(exit 0) |*(exit 0)' -and -not $r.Difference) "$($r.Said) $($r.Difference)"
Test-That 'ours does not come back' (-not $r.Left) $r.Left
Test-That 'the clock does not keep the wrong speed' ($r.Speed -gt 900 -and $r.After -eq 'released') "$($r.Speed), then $($r.After)"

'a rescue that fails tries again'
$r = Invoke-WithClock {
    $before = Get-Everything; $said = Invoke-Program install time
    $good = Start-FailingRescue; $note = @(Get-Notes)[-1]; $failed = $note -like '*could not be put back*'
    [IO.File]::WriteAllText($saved, $good)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $back = Wait-Until { (Get-Service W32Time).Status -eq 'Running' } 90
    Stop-Service W32Time
    [pscustomobject]@{ Said = $said; Failed = $failed; Note = $note; Back = $back; Seconds = [int]$timer.Elapsed.TotalSeconds; Difference = Get-Difference $before (Get-Everything) }
}
Test-That 'the first try fails and says so' $r.Failed "$($r.Said) | $($r.Note)"
Test-That "Windows Time is back after $($r.Seconds) more seconds" ($r.Back -and -not $r.Difference) $r.Difference

'a restart before the rescue has tried again'
$r = Invoke-WithClock {
    Set-Content C:\Users\Public\before.txt (Get-Everything) -NoNewline
    $said = Invoke-Program install time
    $good = Start-FailingRescue; $note = @(Get-Notes)[-1]
    [IO.File]::WriteAllText($saved, $good)
    [pscustomobject]@{ Said = $said; Note = $note; Started = (Get-CimInstance Win32_OperatingSystem).LastBootUpTime }
}
# Not Restart-VM, which is a power cut: Windows would lose the last minute
try { Invoke-Inside { Restart-Computer -Force } } catch { }
[void](Wait-Inside $r.Started.AddSeconds(30))
$after = Invoke-WithClock {
    $back = Wait-Until { (Get-Service W32Time).Status -eq 'Running' } 45; $state = "$((Get-Service W32Time).StartType) $((Get-Service W32Time).Status)"
    Stop-Service W32Time
    [pscustomobject]@{ Back = $back; State = $state; Difference = Get-Difference (Get-Content C:\Users\Public\before.txt -Raw) (Get-Everything); Ours = @(Get-Service 'rewindows-*' | ForEach-Object Name) -join ', ' }
}
Test-That 'the first try fails' ($r.Note -like '*could not be put back*') "$($r.Said) | $($r.Note)"
Test-That 'after the restart, Windows Time comes back by itself' ($after.Back -and -not $after.Difference) "$($after.State) $($after.Difference)"
Test-That 'and ours is gone' (-not $after.Ours) $after.Ours

'who may start the rescue'
$r = Invoke-WithClock {
    [void](Invoke-Program install time)
    $rules = (sc.exe sdshow rewindows-rescue) -join ''
    # An ordinary user must not be able to throw our service out
    $task = 'rewindows-try'; $file = 'C:\Users\Public\try.txt'
    $try = New-ScheduledTaskAction -Execute cmd.exe -Argument "/c sc.exe start rewindows-rescue > $file 2>&1"
    # On a laptop that isn't plugged in, the machine is on battery too, and Windows would let the task wait
    $onBattery = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    [void](Register-ScheduledTask $task -Action $try -Settings $onBattery -User 'NT AUTHORITY\NETWORK SERVICE' -Force)
    Start-ScheduledTask $task
    [void](Wait-Until { (Test-Path $file) -and (Get-Content $file -Raw) } 15); Start-Sleep -Seconds 2
    Unregister-ScheduledTask $task -Confirm:$false
    $answer = "$(Get-Content $file -Raw)"
    $still = "$((Get-Service rewindows-time).Status)"
    [pscustomobject]@{ Rules = $rules; Answer = $answer; Still = $still; Undo = Invoke-Program undo time; Left = @(Get-Leftovers) -join ', ' }
}
Test-That 'another account is refused' ($r.Answer -match 'FAILED 5' -and $r.Still -eq 'Running') "$($r.Answer) $($r.Still)"
Test-That 'and undo still cleans up everything' ($r.Undo -like '*(exit 0)' -and -not $r.Left) "$($r.Undo) $($r.Left)"

Write-Result
