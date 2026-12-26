<#
Proves inside the test machine that file search knows every file, and answers the way launchers
such as Vicinae ask. Every run starts from the machine's saved clean state. Your own Windows is not
touched.

    powershell -ExecutionPolicy Bypass -File lab\test-search.ps1
#>
param(
    [string]$Name = 'rewindows-test',
    [string]$Folder = "C:\VMs\$Name",
    [string]$Program = "$PSScriptRoot\..\target\release\rw-search.exe",
    [string]$CleanState = 'clean'
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

. $PSScriptRoot\machine.ps1
. $PSScriptRoot\launcher.ps1

[void](Start-Clean)
Copy-Inside $Program

$found = Invoke-Inside ([scriptblock]::Create("$launcher`n" + {
    $ErrorActionPreference = 'Stop'
    $exe = 'C:\Users\Public\rw-search.exe'
    $log = 'C:\Users\Public\search.log'
    $folder = "C:\Users\Public\Übung – 图 $(Get-Random)"
    $first = $folder
    [void](New-Item -ItemType Directory $folder)
    'text' | Set-Content "$folder\Größe one.TXT"
    [void](New-Item -ItemType HardLink "$folder\second name.txt" -Target "$folder\Größe one.TXT")

    $before = [Launcher]::List('C:')
    $me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    # As the system, like the service it will be
    $action = New-ScheduledTaskAction -Execute cmd.exe -Argument "/c $exe serve C: $me > $log 2>&1"
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    [void](Register-ScheduledTask search -Action $action -Settings $settings -User SYSTEM -RunLevel Highest)
    $early = [Launcher]::IsThere()
    $window = Start-Process $exe window -PassThru -WindowStyle Hidden
    Start-ScheduledTask search
    $end = (Get-Date).AddSeconds(60)
    while (-not [Launcher]::IsThere() -and (Get-Date) -lt $end) { Start-Sleep -Milliseconds 100 }
    $after = [Launcher]::List('C:')

    $ours = [Launcher]::Ask('', [uint32]::MaxValue, 1)
    $missing = [Launcher]::Missing($before, $after, $ours)
    $extra = [Launcher]::Extra($before, $after, $ours)
    $times = foreach ($text in 'win', 'notepad.exe', 'ext:dll;exe a', '*.txt', 'system32\drivers') {
        $files = [Launcher]::Ask($text, 50, 14)
        '{0}: {1} found, {2:n1} ms' -f $text, [Launcher]::Total, [Launcher]::Milliseconds
    }
    $own = [Launcher]::Ask('größe txt', 50, 14)
    $links = [Launcher]::Ask("`"$folder\`" file:", 50, 1)

    # Keeping up. Each returns how long it took until a search showed the change.
    function Wait-For([string]$text, [string[]]$expected) {
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            $now = @([Launcher]::Ask($text, 50, 1))
            if (($now -join '|') -eq ($expected -join '|')) { return [int]$timer.ElapsedMilliseconds }
            Start-Sleep -Milliseconds 20
        } while ($timer.ElapsedMilliseconds -lt 10000)
        "never, found: $($now -join ' ; ')"
    }
    $new = "$folder\zebra one.txt"
    'a' | Set-Content $new
    $keptUp = [ordered]@{ 'a new file' = Wait-For 'zebra' $new }
    Rename-Item $new 'zebra two.txt'
    $keptUp['a renamed file'] = Wait-For 'zebra' "$folder\zebra two.txt"
    [void](New-Item -ItemType HardLink "$folder\zebra three.txt" -Target "$folder\zebra two.txt")
    $keptUp['a second name'] = Wait-For 'zebra' "$folder\zebra three.txt", "$folder\zebra two.txt"
    Remove-Item "$folder\zebra two.txt"
    $keptUp['only the first name deleted'] = Wait-For 'zebra' "$folder\zebra three.txt"
    Rename-Item $folder 'zoo'
    $folder = 'C:\Users\Public\zoo'
    $keptUp['a renamed folder'] = Wait-For 'zebra' "$folder\zebra three.txt"
    # Changed last, so it has to be the newest
    (Get-Item "$folder\zebra three.txt").LastWriteTime = (Get-Date).AddYears(5)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    while (([Launcher]::Ask('file:', 1, 14))[0] -ne "$folder\zebra three.txt" -and $timer.ElapsedMilliseconds -lt 10000) { Start-Sleep -Milliseconds 20 }
    $keptUp['a new date'] = [int]$timer.ElapsedMilliseconds
    Remove-Item "$folder\zebra three.txt"
    $keptUp['a deleted file'] = Wait-For 'zebra' @()
    # What developer tools make is left out, until it is moved somewhere else
    [void](New-Item -ItemType Directory "$folder\node_modules\package\lib" -Force)
    'a' | Set-Content "$folder\node_modules\package\lib\walrus.js"
    'a' | Set-Content "$folder\walrus mark.txt"
    $keptUp['only the file that is not in node_modules'] = Wait-For 'walrus' "$folder\walrus mark.txt"
    Remove-Item "$folder\walrus mark.txt"
    Move-Item "$folder\node_modules\package" "$folder\mine"
    $keptUp['a folder that comes out of node_modules'] = Wait-For 'walrus' "$folder\mine\lib\walrus.js"
    Move-Item "$folder\mine" "$folder\node_modules\mine"
    $keptUp['a folder that goes into node_modules'] = Wait-For 'walrus' @()
    # Many at once, with more names than fit in one record for the last file
    foreach ($i in 1..20000) { [IO.File]::Create("$folder\giraffe $i").Close() }
    foreach ($i in 1..60) { [void](New-Item -ItemType HardLink "$folder\hippo with quite a long name $i" -Target "$folder\giraffe 1") }
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do { [void][Launcher]::Ask('giraffe', 0, 1); $many = [Launcher]::Total; [void][Launcher]::Ask('hippo', 0, 1); $hippos = [Launcher]::Total
    } while (($many -ne 20000 -or $hippos -ne 60) -and $timer.ElapsedMilliseconds -lt 20000)
    $keptUp["20000 files and 60 names of one (found $many and $hippos)"] = [int]$timer.ElapsedMilliseconds
    $processor = (Get-Process rw-search | Where-Object Id -ne $window.Id).TotalProcessorTime
    Start-Sleep -Seconds 5
    $idle = ((Get-Process rw-search | Where-Object Id -ne $window.Id).TotalProcessorTime - $processor).TotalMilliseconds

    $service = Get-Process rw-search | Where-Object Id -ne $window.Id
    $memory = '{0:n0} MB of memory, {1:n0} MB at most' -f ($service.PrivateMemorySize64 / 1MB), ($service.PeakPagedMemorySize64 / 1MB)
    $service | Stop-Process -Force
    $end = (Get-Date).AddSeconds(5)
    while ([Launcher]::IsThere() -and (Get-Date) -lt $end) { Start-Sleep -Milliseconds 50 }
    [pscustomobject]@{
        Early = $early; Log = "$(Get-Content $log)"; Listed = $after.Count; Ours = $ours.Count; Folder = $first
        Missing = $missing.Count; SomeMissing = @($missing | Select-Object -First 5) -join ' ; '
        Extra = $extra.Count; SomeExtra = @($extra | Select-Object -First 5) -join ' ; '
        Closed = @([Launcher]::Closed | Select-Object -Unique) -join ' ; '
        Times = $times; Memory = $memory; Own = $own -join ' ; '; Links = $links -join ' ; '
        KeptUp = $keptUp; Idle = $idle
        Still = [Launcher]::IsThere()
    }
    $window | Stop-Process -Force
}.ToString()))

"  $($found.Log), $($found.Memory)"
$found.Times | ForEach-Object { "  $_" }
"  folders Windows keeps closed, not compared: $($found.Closed)"
Test-That 'there is no window before the service is ready' (-not $found.Early) $found.Early
Test-That "it found files ($($found.Ours), Windows lists $($found.Listed) with the folders that are left out)" ($found.Ours -gt 30000) $found.Ours
Test-That 'no file is missing' ($found.Missing -eq 0) "$($found.Missing): $($found.SomeMissing)"
Test-That 'no file is made up' ($found.Extra -eq 0) "$($found.Extra): $($found.SomeExtra)"
Test-That 'other alphabets and capital letters work' ($found.Own -eq "$($found.Folder)\Größe one.TXT") $found.Own
Test-That 'both names of a file are found' ($found.Links -eq "$($found.Folder)\Größe one.TXT ; $($found.Folder)\second name.txt") $found.Links
foreach ($what in $found.KeptUp.Keys) {
    $time = $found.KeptUp[$what]
    $most = if ($what -like '20000*') { 5000 } else { 1500 }
    Test-That "it notices $what ($time ms)" ($time -is [int] -and $time -lt $most) $time
}
Test-That "it hardly works when nothing happens ($($found.Idle) ms in 5 s)" ($found.Idle -lt 100) $found.Idle
Test-That 'the window goes away when the service crashes' (-not $found.Still) $found.Still
Write-Result
