# Layout check in parallel windows: the self-test's overflow pass (every
# interface language) at several window sizes and interface scales, each
# (window, scale) in its own sumi window with its own throw-away profile.
# A text past its place in a real language fails the run (see
# crates/sumi-app/src/selftest/overflow.rs).
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\layout-matrix.ps1 -Exe <sumi.exe> -Out <folder> [-Parallel N] [-Langs ru,de]
#
# Window sizes are physical pixels (converted for the system's display
# scale): maximized, 1024x700 and 800x600. Writes layout-matrix.txt into
# -Out and exits 1 when a check failed or a window did not finish.
# Works on Windows PowerShell 5.1.
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [Parameter(Mandatory = $true)][string]$Out,
    [int]$Parallel = 0,
    [string]$Langs = '',
    [int]$TimeoutMinutes = 40
)

$ErrorActionPreference = 'Stop'
$utf8 = New-Object System.Text.UTF8Encoding($false)
New-Item -ItemType Directory -Force -Path $Out | Out-Null

# The system's display scale, read as a DPI-aware process (an unaware one
# is always told 96).
$dpi = 96
try {
    Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;
public static class SumiDpi {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern uint GetDpiForSystem();
}
'@
    [void][SumiDpi]::SetProcessDPIAware()
    $d = [SumiDpi]::GetDpiForSystem()
    if ($d -ge 96) { $dpi = $d }
} catch {}
$k = $dpi / 96.0
function Get-Logical([int]$w, [int]$h) { '{0}x{1}' -f [math]::Round($w / $k), [math]::Round($h / $k) }

$jobs = New-Object System.Collections.ArrayList
foreach ($sc in 100, 125, 150, 200) { [void]$jobs.Add(@{ name = "max-$sc"; window = $null; scales = "$sc" }) }
foreach ($sc in 100, 125, 150) { [void]$jobs.Add(@{ name = "w1024-$sc"; window = (Get-Logical 1024 700); scales = "$sc" }) }
foreach ($sc in 100, 125) { [void]$jobs.Add(@{ name = "w800-$sc"; window = (Get-Logical 800 600); scales = "$sc" }) }

if ($Parallel -le 0) {
    # half the logical processors, 2 to 4 windows
    $Parallel = [math]::Max(2, [math]::Min(4, [int][math]::Floor([Environment]::ProcessorCount / 2)))
}

function Start-Job1($job) {
    $dir = Join-Path $Out $job.name
    $prof = Join-Path $dir 'profile'
    New-Item -ItemType Directory -Force -Path "$prof\Roaming", "$prof\Local", "$dir\out" | Out-Null
    $envs = @{
        APPDATA                 = "$prof\Roaming"
        LOCALAPPDATA            = "$prof\Local"
        SUMI_SELFTEST           = "$dir\out"
        SUMI_SELFTEST_ONLY      = 'overflow'
        SUMI_SELFTEST_SCALES    = $job.scales
        SUMI_SELFTEST_LANGS     = $Langs
        SUMI_WINDOW             = $job.window
    }
    $saved = @{}
    foreach ($key in $envs.Keys) {
        $saved[$key] = [Environment]::GetEnvironmentVariable($key, 'Process')
        $v = $envs[$key]
        if ($v) { [Environment]::SetEnvironmentVariable($key, [string]$v, 'Process') }
        else { [Environment]::SetEnvironmentVariable($key, $null, 'Process') }
    }
    try {
        $p = Start-Process -FilePath $Exe -PassThru -WorkingDirectory (Split-Path $Exe) `
            -RedirectStandardOutput "$dir\out.txt" -RedirectStandardError "$dir\err.txt"
        $null = $p.Handle  # keeps ExitCode available after exit (PowerShell 5.1)
    } finally {
        foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key, $saved[$key], 'Process') }
    }
    return @{ job = $job; proc = $p; dir = $dir; start = Get-Date }
}

$t0 = Get-Date
$queue = New-Object System.Collections.Queue
foreach ($j in $jobs) { $queue.Enqueue($j) }
$running = New-Object System.Collections.ArrayList
$done = New-Object System.Collections.ArrayList
while ($queue.Count -gt 0 -or $running.Count -gt 0) {
    while ($queue.Count -gt 0 -and $running.Count -lt $Parallel) {
        [void]$running.Add((Start-Job1 $queue.Dequeue()))
    }
    Start-Sleep -Milliseconds 1000
    foreach ($r in @($running)) {
        $timedOut = ((Get-Date) - $r.start).TotalMinutes -gt $TimeoutMinutes
        if ($r.proc.HasExited -or $timedOut) {
            if (-not $r.proc.HasExited) { try { $r.proc.Kill() } catch {} ; $r.timedOut = $true }
            $r.seconds = [math]::Round(((Get-Date) - $r.start).TotalSeconds)
            [void]$running.Remove($r)
            [void]$done.Add($r)
        }
    }
}

# Read a file another process may still hold open (the redirected output
# of a window that just closed), retrying for a few seconds.
function Read-Shared([string]$path) {
    if (-not (Test-Path $path)) { return '' }
    for ($i = 0; $i -lt 10; $i++) {
        try {
            $fs = New-Object System.IO.FileStream($path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
            try { return (New-Object System.IO.StreamReader($fs, $utf8)).ReadToEnd() } finally { $fs.Dispose() }
        } catch { Start-Sleep -Milliseconds 500 }
    }
    return ''
}

$lines = New-Object System.Collections.ArrayList
$allOk = $true
$totalPassed = 0
foreach ($r in $done) {
    $text = Read-Shared "$($r.dir)\out.txt"
    $passed = $null; $failed = $null
    if ($text -match 'checks passed=(\d+) failed=(\d+)') { $passed = [int]$Matches[1]; $failed = [int]$Matches[2] }
    $ok = (-not $r.timedOut) -and ($null -ne $passed) -and ($failed -eq 0)
    if (-not $ok) { $allOk = $false }
    if ($passed) { $totalPassed += $passed }
    $win = if ($r.job.window) { $r.job.window } else { 'maximized' }
    $status = if ($r.timedOut) { 'timed out' } elseif ($null -eq $passed) { 'no result' } else { "passed $passed, failed $failed" }
    [void]$lines.Add(("{0,-11} window {1,-10} scale {2,-4} {3,4} s  {4}" -f $r.job.name, $win, $r.job.scales, $r.seconds, $status))
    $err = Read-Shared "$($r.dir)\err.txt"
    foreach ($f in (($err -split "`r?`n") | Where-Object { $_ -like 'selftest: FAILED*' } | Select-Object -First 6)) {
        [void]$lines.Add('    ' + $f)
    }
}
$minutes = [math]::Round(((Get-Date) - $t0).TotalMinutes, 1)
$head = "layout matrix: $($done.Count) windows, $Parallel at a time, system DPI $dpi, $minutes min, checks passed $totalPassed, " +
    $(if ($allOk) { 'all passed' } else { 'FAILURES' })
[IO.File]::WriteAllText((Join-Path $Out 'layout-matrix.txt'), (($head, $lines) | ForEach-Object { $_ }) -join "`r`n", $utf8)
Write-Host $head
$lines | ForEach-Object { Write-Host $_ }
if ($allOk) { exit 0 } else { exit 1 }
