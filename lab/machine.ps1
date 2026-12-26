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

function Copy-Inside($file) {
    $session = New-PSSession -VMName $Name -Credential $login
    Copy-Item -ToSession $session -Path $file -Destination "C:\Users\Public\$(Split-Path $file -Leaf)" -Force
    Remove-PSSession $session
}

# Goes back to the saved clean state and starts the machine
function Start-Clean {
    Restore-VMCheckpoint -VMName $Name -Name $CleanState -Confirm:$false
    # Enough for testing services, and small enough to run beside a browser
    if ((Get-VM $Name).State -eq 'Off') { Set-VMMemory -VMName $Name -StartupBytes 1536MB -MaximumBytes 2GB }
    if ((Get-VM $Name).State -ne 'Running') { Start-VM $Name }
    Wait-Inside
}

function Write-Result {
    if ($script:failed) { "RESULT: $script:failed check(s) failed"; exit 1 }
    'RESULT: all checks passed'
}
