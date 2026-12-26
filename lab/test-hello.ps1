<#
Proves the hello service works inside the test machine: install, run, survive a restart, uninstall.
Every run starts from the machine's saved clean state. Your own Windows is not touched.

    powershell -ExecutionPolicy Bypass -File lab\test-hello.ps1
#>
param(
    [string]$Name = 'rewindows-test',
    [string]$Folder = "C:\VMs\$Name",
    [string]$Program = "$PSScriptRoot\..\target\release\rw-hello.exe",
    [string]$CleanState = 'clean'
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

. $PSScriptRoot\machine.ps1

$look = {
    $s = Get-CimInstance Win32_Service -Filter "Name='rewindows-hello'"
    $log = "$env:ProgramData\rewindows\hello\log.txt"
    [pscustomobject]@{
        Exists  = [bool]$s
        State   = "$($s.State)"
        Start   = "$($s.StartMode)"
        Account = "$($s.StartName)"
        Path    = "$($s.PathName)"
        Log     = if (Test-Path $log) { @(Get-Content $log | ForEach-Object { $_.Split(' ', 2)[1] }) -join ',' } else { '' }
        Files   = @("$env:ProgramFiles\rewindows", "$env:ProgramData\rewindows" | Where-Object { Test-Path $_ }) -join ','
    }
}

$firstStart = Start-Clean
Copy-Inside $Program

'install'
$said = Invoke-Inside { & C:\Users\Public\rw-hello.exe install 2>&1 | ForEach-Object { "$_" }; "exit $LASTEXITCODE" }
Test-That 'the command succeeds' ($said[-1] -eq 'exit 0') ($said -join ' | ')
$now = Invoke-Inside $look
Test-That 'the service is running' ($now.State -eq 'Running') $now.State
Test-That 'it starts with Windows' ($now.Start -eq 'Auto') $now.Start
Test-That 'it uses the low-rights account' ($now.Account -like '*LocalService') $now.Account
Test-That 'it wrote to its log' ($now.Log -eq 'started') $now.Log
$again = Invoke-Inside { & C:\Users\Public\rw-hello.exe install 2>&1 | ForEach-Object { "$_" }; "exit $LASTEXITCODE" }
Test-That 'a second install is refused' ($again[-1] -eq 'exit 1' -and "$again" -match 'already installed') ($again -join ' | ')
$now = Invoke-Inside $look
Test-That 'and leaves the first one running' ($now.State -eq 'Running') $now.State

'restart'
try { Invoke-Inside { Restart-Computer -Force } } catch { }
$secondStart = Wait-Inside $firstStart.AddSeconds(5)
$end = (Get-Date).AddSeconds(60)
do { Start-Sleep -Seconds 1; $now = Invoke-Inside $look } until ($now.State -eq 'Running' -or (Get-Date) -gt $end)
Test-That 'Windows really restarted' ($secondStart -gt $firstStart) "$firstStart then $secondStart"
Test-That 'the service came back by itself' ($now.State -eq 'Running') $now.State
Test-That 'it stopped cleanly, then started again' ($now.Log -eq 'started,stopped,started') $now.Log

'uninstall'
$said = Invoke-Inside { & C:\Users\Public\rw-hello.exe uninstall 2>&1 | ForEach-Object { "$_" }; "exit $LASTEXITCODE" }
Test-That 'the command succeeds' ($said[-1] -eq 'exit 0') ($said -join ' | ')
$now = Invoke-Inside $look
Test-That 'the service is gone' (-not $now.Exists) $now.State
Test-That 'no files are left' ($now.Files -eq '') $now.Files

Write-Result
