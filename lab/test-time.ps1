<#
Proves the clock service inside the test machine, against real time servers: a clock that is a bit
off, years off, or without a network. Your own clock is not touched. Sleep has its own script.

    powershell -ExecutionPolicy Bypass -File lab\test-time.ps1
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

# In milliseconds. Phase 1 has to stay within this.
$close = 50
function Test-Close($what, $clockError) { Test-That "$what ($clockError ms off)" ($clockError -is [double] -and [math]::Abs($clockError) -lt $close) $clockError }

[void](Start-Clean -OwnClock)
Copy-Inside "$Programs\rewindows.exe"
Copy-Inside "$Programs\rw-time.exe"

'install'
$r = Invoke-WithClock {
    # Some servers may already have been asked at startup, so start from a known error
    Stop-Service W32Time; $before = Get-Everything; Set-Content C:\Users\Public\before.txt $before -NoNewline
    Move-Clock 3000
    $said = Invoke-Program install time
    $service = Get-CimInstance Win32_Service -Filter "Name='rewindows-time'"
    $old = Get-Service W32Time
    [void](Wait-Until { Get-Notes } 20)
    [pscustomobject]@{
        Said = $said; Windows = "$($old.StartType) $($old.Status)"; Ours = "$($service.State), $($service.StartMode), $($service.StartName)"
        Path = $service.PathName; Rights = (sc.exe qprivs rewindows-time | Where-Object { $_ -match 'Se\w+Privilege' } | ForEach-Object { ($_ -split ':')[-1].Trim() }) -join ','
        Notes = (Get-Notes) -join ' | '; Error = Get-ClockError; Status = Invoke-Program status
    }
}
Test-That 'install says it worked' ($r.Said -like '*(exit 0)') $r.Said
Test-That 'Windows Time is off' ($r.Windows -eq 'Disabled Stopped') $r.Windows
Test-That 'ours runs, starts with Windows, and is not the system itself' ($r.Ours -eq 'Running, Auto, NT AUTHORITY\LocalService') $r.Ours
Test-That 'it runs from Program Files' ($r.Path -eq '"C:\Program Files\rewindows\rw-time.exe" run' -or $r.Path -eq 'C:\Program Files\rewindows\rw-time.exe run') $r.Path
Test-That 'its only special right is changing the time' ($r.Rights -eq 'SeSystemtimePrivilege') $r.Rights
Test-That 'status knows' ($r.Status -like '*replaced by ours. Undo brings back: manual start, not running*') $r.Status
Test-That 'a clock three seconds ahead is set once' ($r.Notes -match '^The clock was \d\.\d+ seconds ahead, and was set\.$') $r.Notes
Test-Close 'and is right' $r.Error

'small error'
$r = Invoke-WithClock {
    Stop-Service rewindows-time; $released = Get-ClockSpeed
    $speed = Start-Correction -100; $notes = (Get-Notes).Count; $start = Get-ClockError
    $gained, $jump = [Lab.Clock]::Watch(45000)
    Start-Sleep -Seconds 15
    [pscustomobject]@{ Released = $released; Start = $start; Speed = $speed; Gained = [math]::Round($gained, 1); Jump = [math]::Round($jump, 2); End = Get-ClockError; Sets = (Get-Notes).Count - $notes }
}
Test-That 'stopping gives the clock back to Windows' ($r.Released -eq 'released') $r.Released
Test-That "a clock $($r.Start) ms behind runs a millisecond a second faster" ($r.Speed -gt 900 -and $r.Speed -le 1000) $r.Speed
Test-That "in 45 seconds it gains $($r.Gained) ms" ($r.Gained -gt 38 -and $r.Gained -lt 52) $r.Gained
Test-That "without jumping (largest step $($r.Jump) ms)" ($r.Jump -lt 5 -and $r.Sets -eq 0) "$($r.Jump) ms, set $($r.Sets) times"
Test-Close 'after a minute it is close' $r.End

'years off'
foreach ($year in 2001, 2037) {
    $r = Invoke-WithClock ([scriptblock]::Create("`$year = $year`n" + {
        Stop-Service rewindows-time; $notes = (Get-Notes).Count
        $timer = [Diagnostics.Stopwatch]::StartNew(); $real = Get-Date
        [void](Set-Date (Get-Date -Year $year)); $was = (Get-Date).Year
        Start-Service rewindows-time
        $ok = Wait-Until { (Get-Date).Year -ne $year } 20
        # If ours didn't do it, put it right for the rest of the test
        if (-not $ok) { [void](Set-Date ($real + $timer.Elapsed)) }
        [pscustomobject]@{ Was = $was; Fixed = $ok; Seconds = [math]::Round($timer.Elapsed.TotalSeconds, 1); Error = Get-ClockError; Notes = @(Get-Notes)[-1] }
    }))
    Test-That "a clock in $year is set in $($r.Seconds) seconds" ($r.Was -eq $year -and $r.Fixed) "$($r.Was), $($r.Notes)"
    Test-Close 'and is right' $r.Error
}

'no network'
$switch = (Get-VMNetworkAdapter $Name).SwitchName
Disconnect-VMNetworkAdapter -VMName $Name
try {
    $r = Invoke-WithClock {
        Stop-Service rewindows-time; Move-Clock 2000; Start-Service rewindows-time
        $noted = Wait-Until { (Get-Notes)[-1] -like '*or can''t be reached*' } 90
        [pscustomobject]@{ Noted = $noted; Note = (Get-Notes)[-1]; State = "$((Get-Service rewindows-time).Status)"; Speed = Get-ClockSpeed }
    }
} finally { Connect-VMNetworkAdapter -VMName $Name -SwitchName $switch }
Test-That 'it says so once, and keeps running' ($r.Noted -and $r.State -eq 'Running') "$($r.State), $($r.Note)"
Test-That 'without an answer the clock is left alone' ([math]::Abs($r.Speed) -lt 1) $r.Speed
$r = Invoke-WithClock {
    $timer = [Diagnostics.Stopwatch]::StartNew(); $again = Wait-Until { @(Get-Notes)[-2..-1] -like '*agree again*' } 100
    [pscustomobject]@{ Again = $again; Seconds = [int]$timer.Elapsed.TotalSeconds; Error = Get-ClockError; Notes = @(Get-Notes)[-2..-1] -join ' | ' }
}
Test-That "with the network back it goes on by itself, after $($r.Seconds) seconds" ($r.Again) $r.Notes
Test-Close 'and is right' $r.Error

'undo'
$r = Invoke-WithClock {
    # Undo also takes our name out of the event log, so count first
    $back = @((Get-Notes) -like 'Windows had switched*').Count
    $said = Invoke-Program undo time; $after = Get-Everything
    # Years off can make Windows switch its own service back on. Ours switches it off again, but this stays behind.
    if ($back) { $after = $after -replace '(?m)^"DelayedAutostart"=.*\n', '' }
    [pscustomobject]@{ Said = $said; Back = $back; Difference = Get-Difference (Get-Content C:\Users\Public\before.txt -Raw) $after; Left = @(Get-Leftovers) -join ', '; Speed = Get-ClockSpeed }
}
"  Windows switched its own back on $($r.Back) times"
Test-That 'undo says it worked' ($r.Said -like '*(exit 0)') $r.Said
Test-That 'Windows Time is exactly as before' (-not $r.Difference) $r.Difference
Test-That 'nothing of ours is left' (-not $r.Left) $r.Left
Test-That 'the clock runs at its own speed' ($r.Speed -eq 'released') $r.Speed

Write-Result
