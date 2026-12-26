# Shared by the test scripts: talks to the test machine. Load it with ". $PSScriptRoot\machine.ps1".
# Uses $Name, $Folder and $CleanState from the script that loads it.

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
        $all = (@($lines) + "state: $((Get-Service W32Time).Status)") -join "`n"
        # Its countdown to the next time it asks a server, over several lines
        $all -replace '(?m)^"SpecialPollTimeRemaining"=(.*\\\n)*.*\n', ''
    }
    function Get-Difference($before, $after) {
        (Compare-Object ($before -split "`n") ($after -split "`n") | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" }) -join ' ; '
    }
    function Invoke-Program { $said = & $exe @args 2>&1 | ForEach-Object { "$_" }; "$said (exit $LASTEXITCODE)" }
}
function Invoke-WithTools([scriptblock]$command) { Invoke-Inside ([scriptblock]::Create("$tools`n$command")) }

function Copy-Inside($file) {
    $session = New-PSSession -VMName $Name -Credential $login
    Copy-Item -ToSession $session -Path $file -Destination "C:\Users\Public\$(Split-Path $file -Leaf)" -Force
    Remove-PSSession $session
}

# Lets the machine hibernate, the only kind of sleep Hyper-V has. There is no command for this switch.
function Enable-Hibernation {
    $space = 'root\virtualization\v2'
    $settings = Get-WmiObject -Namespace $space -Class Msvm_VirtualSystemSettingData -Filter "ElementName='$Name' AND VirtualSystemType='Microsoft:Hyper-V:System:Realized'"
    $settings.EnableHibernation = $true
    $answer = (Get-WmiObject -Namespace $space -Class Msvm_VirtualSystemManagementService).ModifySystemSettings($settings.GetText(1))
    if ($answer.ReturnValue -notin 0, 4096) { throw "Hyper-V refused hibernation: $($answer.ReturnValue)" }
}

# Puts the machine to sleep for some seconds, and returns what state it was in. Hibernating with one
# of our connections (hvsocket) still open makes Windows inside crash when it wakes up, so the
# machine does it by itself after we have left, and is left alone while it wakes up.
function Suspend-Inside($seconds) {
    Invoke-Inside { [void](Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{ CommandLine = 'powershell.exe -NoProfile -Command "Start-Sleep 5; shutdown.exe /h"' }) }
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while ((Get-VM $Name).State -in 'Running', 'Stopping' -and $timer.Elapsed.TotalSeconds -lt 60) { Start-Sleep -Milliseconds 500 }
    "$((Get-VM $Name).State)"
    Start-Sleep -Seconds $seconds
    Start-VM $Name
    Start-Sleep -Seconds 8
}

# The PC normally keeps the machine's clock right, which would hide what our own service does.
function Stop-HostTime { Invoke-Inside { Set-Service vmictimesync -StartupType Disabled; Stop-Service vmictimesync -Force } }

# Goes back to the saved clean state and starts the machine
function Start-Clean([switch]$Hibernation, [switch]$OwnClock) {
    Restore-VMCheckpoint -VMName $Name -Name $CleanState -Confirm:$false
    # Enough for testing services, and small enough to run beside a browser
    if ($Hibernation) {
        # Needs a fixed amount
        Set-VMMemory -VMName $Name -DynamicMemoryEnabled $false -StartupBytes 1280MB
        Enable-Hibernation
    } elseif ((Get-VM $Name).State -eq 'Off') { Set-VMMemory -VMName $Name -StartupBytes 1GB -MaximumBytes 2GB }
    if ((Get-VM $Name).State -ne 'Running') { Start-VM $Name }
    Wait-Inside
    if ($OwnClock) { Stop-HostTime }
}

function Write-Result {
    if ($script:failed) { "RESULT: $script:failed check(s) failed"; exit 1 }
    'RESULT: all checks passed'
}
