# Shared by the clock tests. Load it after machine.ps1. Everything in $clockTools runs inside.

$clockTools = {
    Add-Type -Namespace Lab -Name Clock -MemberDefinition @'
[DllImport("api-ms-win-core-sysinfo-l1-2-4.dll")] public static extern bool GetSystemTimeAdjustmentPrecise(out ulong now, out ulong normal, out bool released);
[DllImport("kernel32.dll")] static extern void GetSystemTimePreciseAsFileTime(out long time);
// Compares the clock with a timer it can't disturb. Returns what it gained and its largest jump, in milliseconds.
public static double[] Watch(int milliseconds) {
    var timer = System.Diagnostics.Stopwatch.StartNew(); long start, time; double last = 0, jump = 0;
    GetSystemTimePreciseAsFileTime(out start);
    while (timer.ElapsedMilliseconds < milliseconds) {
        System.Threading.Thread.Sleep(20);
        GetSystemTimePreciseAsFileTime(out time);
        double gained = (time - start) / 1e4 - timer.Elapsed.TotalMilliseconds;
        jump = System.Math.Max(jump, System.Math.Abs(gained - last)); last = gained;
    }
    return new double[] { last, jump };
}
'@
    # How far off the clock is, in milliseconds. Asked with Windows' own tool, from a server that
    # our service doesn't use. The best of three.
    function Get-ClockError {
        for ($try = 0; $try -lt 4; $try++) {
            $lines = w32tm.exe /stripchart /computer:time.google.com /samples:3 /period:1 /dataonly
            $found = @($lines | ForEach-Object { if ($_ -match '([+-]\d+\.\d+)s') { 1000 * [double]$Matches[1] } } | Sort-Object)
            if ($found.Count) { return [math]::Round($found[[int][math]::Floor($found.Count / 2)], 1) }
        }
        'no answer'
    }
    # In millionths: 1000 gains a millisecond each second. A higher setting is a slower clock. "released" is a clock that is left alone.
    function Get-ClockSpeed {
        $now = [uint64]0; $normal = [uint64]0; $released = $false
        [void][Lab.Clock]::GetSystemTimeAdjustmentPrecise([ref]$now, [ref]$normal, [ref]$released)
        if ($released) { 'released' } else { [math]::Round(1e6 * ([double]$normal / $now - 1), 1) }
    }
    function Move-Clock($milliseconds) { [void](Set-Date -Adjust ([timespan]::FromMilliseconds($milliseconds))) }
    function Get-Notes { @(Get-WinEvent -FilterHashtable @{ LogName = 'Application'; ProviderName = 'rewindows' } -ErrorAction SilentlyContinue | Sort-Object RecordId | ForEach-Object { $_.Message }) }
    function Wait-Until([scriptblock]$what, $seconds) {
        $timer = [Diagnostics.Stopwatch]::StartNew()
        while ($timer.Elapsed.TotalSeconds -lt $seconds) { if (& $what) { return $true }; Start-Sleep -Milliseconds 250 }
        $false
    }
    # Makes our service work away a small error, in milliseconds, by changing the clock's speed. It
    # sets the clock for the first answer after a start, so the error has to come after that.
    function Start-Correction($milliseconds) {
        Stop-Service rewindows-time; Move-Clock 3000; $sets = @(Get-Notes).Count
        Start-Service rewindows-time
        [void](Wait-Until { @(Get-Notes).Count -gt $sets } 10)
        Move-Clock $milliseconds
        [void](Wait-Until { $speed = Get-ClockSpeed; $speed -ne 'released' -and $speed -gt 900 } 30)
        Get-ClockSpeed
    }
    # What an undo must not leave behind
    function Get-Leftovers {
        @(Get-Service 'rewindows-*' | ForEach-Object Name) + @(Get-Process 'rw-time', 'rw-search' -ErrorAction SilentlyContinue | ForEach-Object Name)
        if (Test-Path "$env:ProgramFiles\rewindows") { @(Get-ChildItem "$env:ProgramFiles\rewindows" -Recurse -File | ForEach-Object FullName) }
        if (Test-Path 'HKLM:\SYSTEM\CurrentControlSet\Services\EventLog\Application\rewindows') { 'event log source' }
    }
}
function Invoke-WithClock([scriptblock]$command) { Invoke-Inside ([scriptblock]::Create("$tools`n$clockTools`n$command")) }
