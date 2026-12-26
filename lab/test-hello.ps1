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

$user, $password = Get-Content "$Folder\login.txt"
$login = New-Object Management.Automation.PSCredential $user, (ConvertTo-SecureString $password -AsPlainText -Force)
$script:failed = 0

function Test-That($what, $ok, $found) {
    if ($ok) { "  ok      $what" } else { $script:failed++; "  FAILED  $what (found: $found)" }
}

# Runs a command inside the test machine
function Invoke-Inside([scriptblock]$command) { Invoke-Command -VMName $Name -Credential $login -ScriptBlock $command }

# Waits until Windows inside answers, and has started later than the given time
function Wait-Inside([datetime]$after = [datetime]::MinValue) {
    $end = (Get-Date).AddMinutes(4)
    while ((Get-Date) -lt $end) {
        try {
            $started = Invoke-Inside { (Get-CimInstance Win32_OperatingSystem).LastBootUpTime }
            if ($started -gt $after) { return $started }
        } catch { }
        Start-Sleep -Seconds 2
    }
    throw 'the test machine did not answer within 4 minutes'
}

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

Restore-VMCheckpoint -VMName $Name -Name $CleanState -Confirm:$false
if ((Get-VM $Name).State -ne 'Running') { Start-VM $Name }
$firstStart = Wait-Inside
$session = New-PSSession -VMName $Name -Credential $login
Copy-Item -ToSession $session -Path $Program -Destination 'C:\Users\Public\rw-hello.exe'
Remove-PSSession $session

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

if ($script:failed) { "RESULT: $script:failed check(s) failed"; exit 1 }
'RESULT: all checks passed'
