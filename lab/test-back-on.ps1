<#
Proves inside the test machine that Windows Time stays off when Windows switches it back on, and
that the safety net still works while that is going on. Your own Windows is not touched.

    powershell -ExecutionPolicy Bypass -File lab\test-back-on.ps1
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
    # What Windows' own repair program does
    function Switch-BackOn($start) { [void](sc.exe config W32Time start= $start); Start-Service W32Time }
    function Get-Both { "$((Get-Service W32Time).StartType) $((Get-Service W32Time).Status), ours $((Get-Service rewindows-time -ErrorAction SilentlyContinue).Status)" }
    function Test-Off { $s = Get-Service W32Time; $s.StartType -eq 'Disabled' -and $s.Status -eq 'Stopped' }
    function Stop-Ours { $p = Get-Process rw-time; Stop-Process -Id $p.Id -Force; $p.WaitForExit(); $p.Id }
    function Wait-Restart($old) { Wait-Until { $p = Get-Process rw-time -ErrorAction SilentlyContinue; $p -and $p.Id -ne $old } 20 }
    # Windows leaves this one behind when it switches the service back on. It means nothing for a manual start.
    function Get-Mine { (Get-Everything) -replace '(?m)^"DelayedAutostart"=.*\n', '' }
})

[void](Start-Clean -OwnClock)
Copy-Inside "$Programs\rewindows.exe"
Copy-Inside "$Programs\rw-time.exe"

'while ours is running'
$r = Invoke-WithClock {
    Stop-Service W32Time; Set-Content C:\Users\Public\before.txt (Get-Mine) -NoNewline
    $said = Invoke-Program install time; $settings = Get-Content $saved -Raw
    # After setting the clock, ours looks again in 15 seconds instead of 5 minutes
    Stop-Service rewindows-time; Move-Clock 3000; $sets = @(Get-Notes).Count; Start-Service rewindows-time
    [void](Wait-Until { @(Get-Notes).Count -gt $sets } 10); $process = (Get-Process rw-time).Id
    Switch-BackOn delayed-auto; $was = Get-Both
    $timer = [Diagnostics.Stopwatch]::StartNew(); $off = Wait-Until { Test-Off } 40; $seconds = [int]$timer.Elapsed.TotalSeconds
    [void](Wait-Until { (Get-Service rewindows-rescue).Status -eq 'Stopped' } 30)
    [pscustomobject]@{ Said = $said; Was = $was; Off = $off; Seconds = $seconds; Now = Get-Both; Note = @(Get-Notes)[-1]
        Same = (Get-Process rw-time).Id -eq $process -and (Get-Content $saved -Raw) -eq $settings; Status = & $exe status }
}
Test-That 'Windows Time is back on' ($r.Was -eq 'Automatic Running, ours Running') "$($r.Said) $($r.Was)"
Test-That "after $($r.Seconds) seconds it is off again" ($r.Off -and $r.Now -eq 'Disabled Stopped, ours Running') $r.Now
Test-That 'ours was not disturbed, and the saved settings are the same' $r.Same $r.Same
Test-That 'the event log says so' ($r.Note -eq 'Windows had switched Windows Time back on. It is off again.') $r.Note
Test-That 'status is happy' ($r.Status -like '*replaced by ours. Undo brings back: manual start, not running*') $r.Status

'a rescue nobody needs'
$r = Invoke-WithClock {
    Start-Service rewindows-rescue -ErrorAction SilentlyContinue; Start-Sleep -Seconds 3; $running = Get-Both
    Stop-Service rewindows-time; [void](sc.exe start rewindows-rescue); Start-Sleep -Seconds 3; $stopped = Get-Both
    Start-Service rewindows-time -ErrorAction SilentlyContinue
    [pscustomobject]@{ Running = $running; Stopped = $stopped }
}
Test-That 'does nothing while ours runs' ($r.Running -eq 'Disabled Stopped, ours Running') $r.Running
Test-That 'or when somebody stopped ours' ($r.Stopped -eq 'Disabled Stopped, ours Stopped') $r.Stopped

'after a restart'
$started = Invoke-WithClock {
    if (-not (Get-Service rewindows-time -ErrorAction SilentlyContinue)) { [void](Invoke-Program install time) }
    [void](sc.exe config W32Time start= auto); (Get-CimInstance Win32_OperatingSystem).LastBootUpTime
}
try { Invoke-Inside { Restart-Computer -Force } } catch { }
[void](Wait-Inside $started.AddSeconds(30))
$r = Invoke-WithClock { [void](Wait-Until { (Test-Off) -and (Get-Service rewindows-time).Status -eq 'Running' } 45); Get-Both }
Test-That 'only ours runs' ($r -eq 'Disabled Stopped, ours Running') $r

'the last crash while the rescue is busy'
$r = Invoke-WithClock {
    for ($i = 0; $i -lt 2; $i++) { [void](Wait-Restart (Stop-Ours)) }
    Switch-BackOn auto
    # Windows can't start the rescue for this crash, because it is running already
    [void](sc.exe start rewindows-rescue); [void](Stop-Ours)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    $back = Wait-Until { -not (Get-Service 'rewindows-*') -and (Get-Service W32Time).Status -eq 'Running' } 90
    [pscustomobject]@{ Back = $back; Seconds = [int]$timer.Elapsed.TotalSeconds; Now = Get-Both; Notes = @(Get-Notes)[-2..-1] -join ' | ' }
}
Test-That "Windows Time is back after $($r.Seconds) seconds" ($r.Back -and $r.Now -eq 'Manual Running, ours ') "$($r.Now) $($r.Notes)"

'undo while the rescue is busy'
$r = Invoke-WithClock {
    $bad = @()
    for ($i = 0; $i -lt 5; $i++) {
        if ((Get-Service W32Time).Status -ne 'Stopped') { Stop-Service W32Time }
        $install = Invoke-Program install time; Switch-BackOn auto
        [void](sc.exe start rewindows-rescue); Start-Sleep -Milliseconds (60 * $i)
        $undo = Invoke-Program undo time; Start-Sleep -Seconds 1
        $now = Get-Both; $left = @(Get-Leftovers) -join ', '
        if ("$install|$undo" -notlike '*(exit 0)|*(exit 0)' -or $now -ne 'Manual Stopped, ours ' -or $left) { $bad += "$i`: $install | $undo | $now | $left" }
    }
    [pscustomobject]@{ Bad = $bad -join ' ; '; Difference = Get-Difference (Get-Content C:\Users\Public\before.txt -Raw) (Get-Mine) }
}
Test-That 'five times, nothing gets in the way' (-not $r.Bad) $r.Bad
Test-That 'and Windows Time is as before' (-not $r.Difference) $r.Difference

Write-Result
