<#
Proves inside the test machine that the services nobody needs can be switched off, that Windows is
fine without them after a restart, and that undo puts every setting back. Your own Windows is not
touched.

    powershell -ExecutionPolicy Bypass -File lab\test-off.ps1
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

$more = {
    # The names come from the program itself, so none can be forgotten here
    function Get-Names { & $exe status | ForEach-Object { if ($_ -match '^(\w+), for ') { $Matches[1] } } }
    function Get-Stored($service) {
        reg.exe export "HKLM\SYSTEM\CurrentControlSet\Services\$service" "$env:TEMP\one.reg" /y | Out-Null
        # File sharing gives itself a new one at every start, also without us
        $own = if ($service -eq 'LanmanServer') { '^"Guid"=' } else { '^$' }
        (Get-Content "$env:TEMP\one.reg" | Where-Object { $_ -notmatch $own }) -join "`n"
    }
    function Get-Now($service) { $s = Get-CimInstance Win32_Service -Filter "Name='$service'"; "$($s.StartMode) $($s.State)" }
    function Get-Health {
        $dns = [bool](Resolve-DnsName example.com -ErrorAction SilentlyContinue)
        $web = try { (Invoke-WebRequest https://example.com -UseBasicParsing -TimeoutSec 15).StatusCode } catch { "$_" }
        $sound = (Get-Service AudioSrv).Status; $desktop = [bool](Get-Process explorer -ErrorAction SilentlyContinue)
        "dns $dns, web $web, sound $sound, desktop $desktop"
    }
}
$tools = [scriptblock]::Create("$tools`n$more")

[void](Start-Clean)
Copy-Inside "$Programs\rewindows.exe"
$before = Invoke-WithTools {
    $all = @(Get-Names)
    $saved = foreach ($n in $all) { [pscustomobject]@{ Name = $n; Stored = Get-Stored $n; Now = Get-Now $n } }
    $saved | ConvertTo-Json | Set-Content C:\Users\Public\before.json
    [pscustomobject]@{ Names = $all; Now = @($saved | ForEach-Object { "$($_.Name) $($_.Now)" }) -join ', '; Health = Get-Health }
}
"  here: $($before.Now)"
"  before: $($before.Health)"
Test-That 'there are enough of them to try' ($before.Names.Count -ge 8) $before.Names.Count

$r = Invoke-WithTools {
    $said = foreach ($n in Get-Names) { Invoke-Program off $n }
    [pscustomobject]@{ Failed = @($said | Where-Object { $_ -notlike '*(exit 0)' }) -join ' ; '
        On = @(Get-Names | Where-Object { (Get-Now $_) -ne 'Disabled Stopped' }) -join ', '
        Started = (Get-CimInstance Win32_OperatingSystem).LastBootUpTime }
}
Test-That 'all of them go off' (-not $r.Failed -and -not $r.On) "$($r.Failed) $($r.On)"

try { Invoke-Inside { Restart-Computer -Force } } catch { }
[void](Wait-Inside $r.Started.AddSeconds(30))
$r = Invoke-WithTools {
    $end = (Get-Date).AddSeconds(60)
    do { Start-Sleep 3; $health = Get-Health } while ($health -notlike 'dns True, web 200, sound Running, desktop True' -and (Get-Date) -lt $end)
    $status = & $exe status
    $start = (Get-CimInstance Win32_OperatingSystem).LastBootUpTime
    $names = @(Get-Names)
    [pscustomobject]@{ On = @($names | Where-Object { (Get-Now $_) -ne 'Disabled Stopped' }) -join ', '; Health = $health
        Known = @($status | Where-Object { $_ -like '*: off. Undo brings back: *' }).Count -eq $names.Count
        Trouble = @(Get-WinEvent -FilterHashtable @{ LogName = 'System'; ProviderName = 'Service Control Manager'; Level = 1, 2; StartTime = $start } -ErrorAction SilentlyContinue | ForEach-Object { $_.Message }) -join ' ; ' }
}
Test-That 'they are still off after a restart' (-not $r.On) $r.On
Test-That 'status knows what undo brings back' $r.Known $r.Known
Test-That 'network, sound and desktop work without them' ($r.Health -eq $before.Health) $r.Health
Test-That 'no other service misses them' (-not $r.Trouble) $r.Trouble

$r = Invoke-WithTools {
    $said = foreach ($n in Get-Names) { Invoke-Program undo $n.ToLower() }
    # Windows PowerShell gives the list as a single thing, unless it is kept first
    $before = Get-Content C:\Users\Public\before.json -Raw | ConvertFrom-Json
    $wrong = foreach ($b in $before) {
        $difference = Get-Difference $b.Stored (Get-Stored $b.Name)
        if ($difference) { "$($b.Name): $difference" }
        if ($b.Now -like '*Running' -and (Get-Now $b.Name) -ne $b.Now) { "$($b.Name): $(Get-Now $b.Name) instead of $($b.Now)" }
    }
    [pscustomobject]@{ Failed = @($said | Where-Object { $_ -notlike '*(exit 0)' }) -join ' ; '; Wrong = $wrong -join ' || '
        Compared = @($before).Count; Left = Test-Path "$env:ProgramFiles\rewindows" }
}
Test-That 'undo works for all of them' (-not $r.Failed) $r.Failed
Test-That 'every setting is as before' (-not $r.Wrong -and $r.Compared -ge 8) "$($r.Compared) compared: $($r.Wrong)"
Test-That 'nothing of ours is left' (-not $r.Left) $r.Left

Write-Result
