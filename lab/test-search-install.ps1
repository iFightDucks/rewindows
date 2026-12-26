<#
Proves inside the test machine that file search can take the place of Windows Search, and that
everything is put back afterwards. Your own Windows is not touched.

    powershell -ExecutionPolicy Bypass -File lab\test-search-install.ps1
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
. $PSScriptRoot\launcher.ps1

# Waits for the window, asks one question, and writes down what it found
$asker = [scriptblock]::Create("param(`$text)`n$launcher`n" + {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while (-not [Launcher]::IsThere() -and $timer.ElapsedMilliseconds -lt 25000) { Start-Sleep -Milliseconds 100 }
    $answer = if ([Launcher]::IsThere()) { @([Launcher]::Ask($text, 50, 1)) -join '|' } else { 'no window' }
    [IO.File]::WriteAllText('C:\Users\Public\answer.new', $answer)
    Move-Item C:\Users\Public\answer.new C:\Users\Public\answer.txt -Force
})

$clockTools = [scriptblock]::Create("$clockTools`n" + {
    $onBattery = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    # Asks the way a launcher does: in the user's own session, and without administrator rights
    function Get-Answer($text) {
        Remove-Item C:\Users\Public\answer.txt -ErrorAction SilentlyContinue
        $ask = New-ScheduledTaskAction -Execute powershell.exe -Argument "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File C:\Users\Public\asker.ps1 `"$text`""
        $who = New-ScheduledTaskPrincipal -UserId $env:USERNAME -LogonType Interactive -RunLevel Limited
        [void](Register-ScheduledTask ask -Action $ask -Settings $onBattery -Principal $who -Force)
        Start-ScheduledTask ask
        [void](Wait-Until { Test-Path C:\Users\Public\answer.txt } 45)
        Unregister-ScheduledTask ask -Confirm:$false
        if (Test-Path C:\Users\Public\answer.txt) { Get-Content C:\Users\Public\answer.txt -Raw -Encoding UTF8 } else { 'no answer' }
    }
    # Everything Windows stores about the service, plus whether it is running
    function Get-Search {
        reg.exe export HKLM\SYSTEM\CurrentControlSet\Services\WSearch "$env:TEMP\search.reg" /y | Out-Null
        (@(Get-Content "$env:TEMP\search.reg") + "state: $((Get-Service WSearch).Status)") -join "`n"
    }
    function Get-Both { "ours $((Get-Service rewindows-search -ErrorAction SilentlyContinue).Status), Windows' own $((Get-Service WSearch).StartType) $((Get-Service WSearch).Status)" }
    function Get-Ours { (Get-CimInstance Win32_Service -Filter "Name='rewindows-search'").ProcessId }
    function Get-Helper { Get-CimInstance Win32_Process -Filter "Name='rw-search.exe'" | Where-Object CommandLine -like '* window' }
    function Stop-Ours { $id = Get-Ours; Stop-Process -Id $id -Force; $id }
    function Wait-Restart($old) { Wait-Until { $id = Get-Ours; $id -and $id -ne $old -and (Get-Service rewindows-search).Status -eq 'Running' } 25 }
})
$notepad = '*C:\Windows\System32\notepad.exe*'

[void](Start-Clean)
Copy-Inside "$Programs\rewindows.exe"
Copy-Inside "$Programs\rw-search.exe"
Copy-Inside "$Programs\rw-time.exe"
$file = Join-Path $env:TEMP 'asker.ps1'
[IO.File]::WriteAllText($file, "$asker", [Text.UTF8Encoding]::new($true))
Copy-Inside $file
Remove-Item $file

'next to Windows Search'
$r = Invoke-WithClock {
    [void](Wait-Until { (Get-Service WSearch).Status -eq 'Running' } 150)
    $before = Get-Search; Set-Content C:\Users\Public\before.txt $before -NoNewline
    $said = Invoke-Program try search
    $answer = Get-Answer 'notepad.exe'
    $helper = Get-Helper; $owner = (Invoke-CimMethod $helper -MethodName GetOwner).User
    'x' | Set-Content 'C:\Users\Public\brand new zebra.txt'
    $new = Get-Answer 'zebra'
    $during = Get-Both; $status = "$(& $exe status)"; $changed = Get-Difference $before (Get-Search)
    $undo = Invoke-Program undo search
    [pscustomobject]@{ Said = $said; Answer = $answer; Session = $helper.SessionId; Owner = $owner; Me = $env:USERNAME; New = $new
        During = $during; Status = $status; Changed = $changed; Undo = $undo; Difference = Get-Difference $before (Get-Search); Left = @(Get-Leftovers) -join ', ' }
}
Test-That 'ours starts' ($r.Said -like '*next to WSearch*(exit 0)') $r.Said
Test-That 'a launcher without special rights gets answers' ($r.Answer -like $notepad) $r.Answer
Test-That 'and sees a new file' ($r.New -eq 'C:\Users\Public\brand new zebra.txt') $r.New
Test-That "the part that answers runs as the user, in their session" ($r.Session -ge 1 -and $r.Owner -eq $r.Me) "$($r.Session) $($r.Owner)"
Test-That 'Windows Search is left alone' ($r.During -eq "ours Running, Windows' own Automatic Running" -and -not $r.Changed) "$($r.During) $($r.Changed)"
Test-That 'status says so' ($r.Status -like '*Ours runs next to it*') $r.Status
Test-That 'undo leaves nothing of ours' ($r.Undo -like '*(exit 0)' -and -not $r.Difference -and -not $r.Left) "$($r.Undo) $($r.Difference) $($r.Left)"

'in the place of Windows Search'
$r = Invoke-WithClock {
    $said = Invoke-Program install search
    $during = Get-Both; $answer = Get-Answer 'notepad.exe'; $status = "$(& $exe status)"
    $old = (Get-Helper).ProcessId; Stop-Process -Id $old -Force
    $helper = Wait-Until { $h = Get-Helper; $h -and $h.ProcessId -ne $old } 15
    # As a Windows update might
    Set-Service WSearch -StartupType Automatic; Start-Service WSearch
    Restart-Service rewindows-search
    $off = Wait-Until { (Get-Service WSearch).Status -eq 'Stopped' -and (Get-Service WSearch).StartType -eq 'Disabled' } 30
    $note = @(Get-Notes)[-1]
    # Another account must not get to see the names of the user's files
    $try = New-ScheduledTaskAction -Execute powershell.exe -Argument '-NoProfile -Command "& { try { [IO.File]::Open(''\\.\pipe\rewindows-search'', ''Open'', ''Read''); ''open'' } catch { $_.Exception.InnerException.GetType().Name } } | Set-Content C:\Users\Public\try.txt"'
    [void](Register-ScheduledTask try -Action $try -Settings $onBattery -User 'NT AUTHORITY\NETWORK SERVICE' -Force)
    Start-ScheduledTask try; [void](Wait-Until { (Test-Path C:\Users\Public\try.txt) -and (Get-Content C:\Users\Public\try.txt) } 20)
    Unregister-ScheduledTask try -Confirm:$false
    [pscustomobject]@{ Said = $said; During = $during; Answer = $answer; Status = $status; Helper = $helper; Off = $off; Note = $note
        Other = "$(Get-Content C:\Users\Public\try.txt -ErrorAction SilentlyContinue)"; Started = (Get-CimInstance Win32_OperatingSystem).LastBootUpTime }
}
Test-That 'Windows Search is off and ours runs' ($r.Said -like '*(exit 0)' -and $r.During -eq "ours Running, Windows' own Disabled Stopped") "$($r.Said) $($r.During)"
Test-That 'launchers get answers' ($r.Answer -like $notepad) $r.Answer
Test-That 'status says so' ($r.Status -like '*replaced by ours. Undo brings back: automatic start (delayed), running*') $r.Status
Test-That 'the part that answers comes back when it is killed' $r.Helper $r.Helper
Test-That 'Windows Search goes off again when Windows switches it on' ($r.Off -and $r.Note -like '*It is off again.') "$($r.Off) $($r.Note)"
Test-That 'another account is refused' ($r.Other -eq 'UnauthorizedAccessException') $r.Other

'after a restart'
try { Invoke-Inside { Restart-Computer -Force } } catch { }
[void](Wait-Inside $r.Started.AddSeconds(30))
$r = Invoke-WithClock {
    [void](Wait-Until { Get-Process explorer -ErrorAction SilentlyContinue } 60)
    [pscustomobject]@{ Answer = Get-Answer 'notepad.exe'; Both = Get-Both }
}
Test-That 'ours starts by itself and answers' ($r.Answer -like $notepad) $r.Answer
Test-That 'Windows Search is still off' ($r.Both -eq "ours Running, Windows' own Disabled Stopped") $r.Both

'crash three times'
$r = Invoke-WithClock {
    $first = Stop-Ours; $again = Wait-Restart $first; $second = Stop-Ours; $again = (Wait-Restart $second) -and $again
    [void](Stop-Ours); $timer = [Diagnostics.Stopwatch]::StartNew()
    $back = Wait-Until { (Get-Service WSearch).Status -eq 'Running' } 40; $seconds = [math]::Round($timer.Elapsed.TotalSeconds, 1)
    [void](Wait-Until { -not (Get-Service 'rewindows-*') } 15); Start-Sleep -Seconds 6
    [pscustomobject]@{ Again = $again; Back = $back; Seconds = $seconds; Note = @(Get-Notes)[-1]; Left = @(Get-Leftovers) -join ', '
        Difference = Get-Difference (Get-Content C:\Users\Public\before.txt -Raw) (Get-Search) }
}
Test-That 'after the first two crashes ours starts again' $r.Again $r.Again
Test-That "after the third, Windows Search is back within $($r.Seconds) seconds" $r.Back $r.Back
Test-That 'the event log says why' ($r.Note -eq 'The Rust file search kept crashing, so it was removed. Windows Search is back.') $r.Note
Test-That 'its settings are exactly as before' (-not $r.Difference) $r.Difference
Test-That 'only the rescue program is left' ($r.Left -eq 'C:\Program Files\rewindows\rewindows.exe, event log source') $r.Left

'together with the clock'
$r = Invoke-WithClock {
    $said = "$(Invoke-Program install time) $(Invoke-Program install search) $(Invoke-Program undo search)"
    $clock = "$((Get-Service rewindows-time).Status)"; $rescue = (Test-Path "$env:ProgramFiles\rewindows\rewindows.exe") -and [bool](Get-Service rewindows-rescue)
    $difference = Get-Difference (Get-Content C:\Users\Public\before.txt -Raw) (Get-Search)
    $undo = Invoke-Program undo time
    [pscustomobject]@{ Said = $said; Clock = $clock; Rescue = $rescue; Difference = $difference; Undo = $undo; Left = @(Get-Leftovers) -join ', ' }
}
Test-That 'undoing the search leaves the clock and its rescue alone' ($r.Clock -eq 'Running' -and $r.Rescue) "$($r.Said) $($r.Clock) $($r.Rescue)"
Test-That 'Windows Search is exactly as before' (-not $r.Difference) $r.Difference
Test-That 'after both are undone nothing is left' ($r.Undo -like '*(exit 0)' -and -not $r.Left) "$($r.Undo) $($r.Left)"

Write-Result
