<#
Creates the Windows 11 test machine in Hyper-V, with nobody clicking through setup.

    powershell -ExecutionPolicy Bypass -File lab\new-test-machine.ps1 -Iso <Windows 11 image>

Running it accepts the Windows licence terms of the image you give it.
Everything goes in one folder. If anything fails, only what this script made is removed.
#>
param(
    [Parameter(Mandatory)][string]$Iso,
    [string]$Name = 'rewindows-test',
    [string]$Folder = "C:\VMs\$Name",
    [string]$Log = "$env:TEMP\new-test-machine.log"
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$me = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
if (-not $me.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    # Making and filling a virtual disk needs administrator rights.
    Set-Content -Path $Log -Value 'waiting for the admin prompt' -Encoding utf8
    try {
        Start-Process powershell.exe -Verb RunAs -WindowStyle Hidden -ArgumentList @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`"",
            '-Iso', "`"$Iso`"", '-Name', "`"$Name`"", '-Folder', "`"$Folder`"", '-Log', "`"$Log`"")
        "approved, progress is in $Log"
    } catch {
        Add-Content -Path $Log -Value "FAILED: $($_.Exception.Message)" -Encoding utf8
        "not started: $($_.Exception.Message)"
    }
    return
}

function Write-Step($text) { Add-Content -Path $Log -Value "$(Get-Date -Format HH:mm:ss) $text" -Encoding utf8 }

$answers = @'
<?xml version="1.0" encoding="utf-8"?>
<unattend xmlns="urn:schemas-microsoft-com:unattend" xmlns:wcm="http://schemas.microsoft.com/WMIConfig/2002/State">
  <settings pass="specialize">
    <component name="Microsoft-Windows-Shell-Setup" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">
      <ComputerName>RW-TEST</ComputerName>
      <TimeZone>UTC</TimeZone>
    </component>
    <component name="Microsoft-Windows-Deployment" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">
      <RunSynchronous>
        <RunSynchronousCommand wcm:action="add">
          <Order>1</Order>
          <Description>No updates or surprise restarts in the middle of a test</Description>
          <Path>reg add HKLM\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU /v NoAutoUpdate /t REG_DWORD /d 1 /f</Path>
        </RunSynchronousCommand>
        <RunSynchronousCommand wcm:action="add">
          <Order>2</Order>
          <Description>Lets the host run commands with full rights inside the test machine</Description>
          <Path>reg add HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System /v LocalAccountTokenFilterPolicy /t REG_DWORD /d 1 /f</Path>
        </RunSynchronousCommand>
      </RunSynchronous>
    </component>
  </settings>
  <settings pass="oobeSystem">
    <component name="Microsoft-Windows-International-Core" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">
      <InputLocale>0409:00000409</InputLocale>
      <SystemLocale>en-US</SystemLocale>
      <UILanguage>en-US</UILanguage>
      <UserLocale>en-US</UserLocale>
    </component>
    <component name="Microsoft-Windows-Shell-Setup" processorArchitecture="amd64" publicKeyToken="31bf3856ad364e35" language="neutral" versionScope="nonSxS">
      <OOBE>
        <HideEULAPage>true</HideEULAPage>
        <HideOnlineAccountScreens>true</HideOnlineAccountScreens>
        <HideWirelessSetupInOOBE>true</HideWirelessSetupInOOBE>
        <ProtectYourPC>3</ProtectYourPC>
      </OOBE>
      <UserAccounts>
        <LocalAccounts>
          <LocalAccount wcm:action="add">
            <Name>tester</Name>
            <Group>Administrators</Group>
            <Password><Value>@PASSWORD@</Value><PlainText>true</PlainText></Password>
          </LocalAccount>
        </LocalAccounts>
      </UserAccounts>
      <AutoLogon>
        <Enabled>true</Enabled>
        <Username>tester</Username>
        <LogonCount>999</LogonCount>
        <Password><Value>@PASSWORD@</Value><PlainText>true</PlainText></Password>
      </AutoLogon>
    </component>
  </settings>
</unattend>
'@

$disk = "$Folder\windows.vhdx"
$madeFolder = $false; $madeMachine = $false; $mountedIso = $false; $built = $false
Set-Content -Path $Log -Value "$(Get-Date -Format HH:mm:ss) started" -Encoding utf8
try {
    if (Get-VM -Name $Name -ErrorAction SilentlyContinue) { throw "a machine called $Name already exists" }
    if (Test-Path $Folder) { throw "$Folder already exists" }
    New-Item -ItemType Directory -Path $Folder | Out-Null
    $madeFolder = $true

    # A random password, only for this machine
    $bytes = New-Object byte[] 18
    [Security.Cryptography.RandomNumberGenerator]::Create().GetBytes($bytes)
    $password = 'Rw1-' + ([Convert]::ToBase64String($bytes) -replace '[+/=]', 'x')
    Set-Content -Path "$Folder\login.txt" -Value 'tester', $password -Encoding ascii

    if (-not (Get-DiskImage -ImagePath $Iso).Attached) { Mount-DiskImage -ImagePath $Iso | Out-Null; $mountedIso = $true }
    $source = "$((Get-DiskImage -ImagePath $Iso | Get-Volume).DriveLetter):\sources\install.wim"
    $images = @(Get-WindowsImage -ImagePath $source)
    $images | ForEach-Object { Write-Step "in the image: $($_.ImageIndex) $($_.ImageName)" }
    $image = $images[0]

    New-VHD -Path $disk -SizeBytes 60GB -Dynamic | Out-Null
    $number = (Mount-VHD -Path $disk -Passthru | Get-Disk).Number
    $check = Get-Disk -Number $number
    # Never format anything except the empty disk made two lines up
    if ($check.Location -ne $disk -or $check.PartitionStyle -ne 'RAW') { throw "disk $number is not the new virtual disk" }
    Initialize-Disk -Number $number -PartitionStyle GPT
    $free = @([char[]](71..90) | Where-Object { -not (Test-Path "${_}:\") })
    $boot, $windows = $free[0], $free[1]
    $bootPart = New-Partition -DiskNumber $number -Size 260MB -DriveLetter $boot
    Format-Volume -Partition $bootPart -FileSystem FAT32 -NewFileSystemLabel 'System' -Force -Confirm:$false | Out-Null
    $windowsPart = New-Partition -DiskNumber $number -UseMaximumSize -DriveLetter $windows
    Format-Volume -Partition $windowsPart -FileSystem NTFS -NewFileSystemLabel 'Windows' -Force -Confirm:$false | Out-Null
    Write-Step "virtual disk ready, copying $($image.ImageName)"

    Expand-WindowsImage -ImagePath $source -Index $image.ImageIndex -ApplyPath "${windows}:\" | Out-Null
    Write-Step 'Windows copied'
    New-Item -ItemType Directory -Force -Path "${windows}:\Windows\Panther" | Out-Null
    [IO.File]::WriteAllText("${windows}:\Windows\Panther\unattend.xml", $answers.Replace('@PASSWORD@', $password))
    & "$env:SystemRoot\System32\bcdboot.exe" "${windows}:\Windows" /s "${boot}:" /f UEFI | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "bcdboot failed with $LASTEXITCODE" }
    Set-Partition -DiskNumber $number -PartitionNumber $bootPart.PartitionNumber -GptType '{c12a7328-f81f-11d2-ba4b-00a0c93ec93b}'
    Dismount-VHD -Path $disk

    New-VM -Name $Name -Generation 2 -MemoryStartupBytes 2GB -VHDPath $disk -Path $Folder -SwitchName 'Default Switch' | Out-Null
    $madeMachine = $true
    Set-VM -Name $Name -ProcessorCount 4 -DynamicMemory -MemoryMinimumBytes 1GB -MemoryMaximumBytes 4GB `
        -AutomaticCheckpointsEnabled $false -CheckpointType Standard `
        -AutomaticStartAction Nothing -AutomaticStopAction ShutDown
    Set-VMFirmware -VMName $Name -EnableSecureBoot On -FirstBootDevice (Get-VMHardDiskDrive -VMName $Name)
    $built = $true
    Write-Step 'test machine created'
} catch {
    Write-Step "FAILED: $($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))"
    if ($madeMachine) { Stop-VM -Name $Name -TurnOff -Force -ErrorAction SilentlyContinue; Remove-VM -Name $Name -Force -ErrorAction SilentlyContinue }
    if ($madeFolder) {
        Dismount-VHD -Path $disk -ErrorAction SilentlyContinue
        Remove-Item -Path $Folder -Recurse -Force -ErrorAction SilentlyContinue
        Write-Step 'removed what was made'
    }
} finally {
    if ($mountedIso) { Dismount-DiskImage -ImagePath $Iso | Out-Null }
}
if (-not $built) { exit 1 }

# Starting is separate: too little free memory must not throw away a finished machine.
try {
    Start-VM -Name $Name
    Write-Step 'started'
} catch {
    Write-Step "not started, but the machine is kept: $($_.Exception.Message)"
}
Write-Step 'FINISHED'
