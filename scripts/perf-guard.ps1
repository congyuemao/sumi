<#
Performance guard: is the current code much slower than the previous release?

    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/perf-guard.ps1 [-Base <revision>] [-Limit 2] [-Rounds 2] [-Offline]

Builds sumi-bench from the base revision (default: the newest v* tag before
HEAD) and from the working tree, runs the portable quick cases of both on this
machine one after the other (-Rounds times, alternating), and compares the
fastest sample of every case. It fails when a case takes more than -Limit
times as long as before (and at least 2 ms longer).

Comparing two builds on the same machine at the same time is what makes this
work on CI runners, whose speed differs from run to run: a stored baseline
from another machine would not. The cases are the ones that need neither
system fonts nor local sample files (brushes, compositing, undo, selection,
canvas operations, file saving and loading, pen layers); memory and GPU cases
are left out.

The comparison is written to <Out>/report.md and, on GitHub Actions, to the
job summary. Builds go to CARGO_TARGET_DIR when it is set (CI shares the
package build's), otherwise to <Out>/target, so the everyday target directory
is not rebuilt.
#>
param(
    [string]$Base,
    [double]$Limit = 2,
    [int]$Rounds = 2,
    [string]$Out = 'target/perf-guard',
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
Set-Location $root

function Invoke-Git([string[]]$GitArgs) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $result = & git @GitArgs 2>$null
    $ErrorActionPreference = $previous
    if ($LASTEXITCODE -ne 0) { return $null }
    return $result
}

if (-not $Base) {
    $Base = Invoke-Git @('describe', '--tags', '--abbrev=0', '--match', 'v*', 'HEAD^')
    if (-not $Base) { throw 'No earlier v* tag (a shallow clone has none): pass -Base <revision>.' }
}
$commit = Invoke-Git @('rev-parse', '--verify', "$Base^{commit}")
if (-not $commit) { throw "Unknown revision $Base." }
Write-Host "Performance guard: $Base ($($commit.Substring(0, 10))) against the working tree"

$Out = [IO.Path]::GetFullPath((Join-Path $root $Out))
# Each run starts by deleting the folders of the last one. A marker file says
# that they are this script's: -Out may name a folder that holds someone's own
# 'runs' or 'base'.
$marker = Join-Path $Out '.perf-guard'
$stale = @('runs', 'base') | ForEach-Object { Join-Path $Out $_ } | Where-Object { Test-Path $_ }
if ($stale) {
    $ours = (Test-Path $marker) -or $Out.StartsWith((Join-Path $root 'target') + '\', [StringComparison]::OrdinalIgnoreCase)
    if (-not $ours) { throw "$Out already has '$(Split-Path -Leaf @($stale)[0])' and was not made by this script; give -Out an empty folder." }
    # Not silently: half-deleted old results would be mixed with the new ones.
    Remove-Item -Recurse -Force $stale -ErrorAction Stop
}
New-Item -ItemType Directory -Force (Join-Path $Out 'runs') | Out-Null
Set-Content -Path $marker -Value 'Made by scripts/perf-guard.ps1; it deletes runs/ and base/ here.' -Encoding ascii
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $Out 'target' }
$cargoArgs = @('build', '--release', '--locked', '-p', 'sumi-bench')
if ($Offline) { $cargoArgs += '--offline' }

# Both builds share one target directory, so the base build reuses the
# compiled dependencies; each program is copied out before the next build.
$zip = Join-Path $Out 'base.zip'
$baseDir = Join-Path $Out 'base'
& git archive --format=zip -o $zip $commit
if ($LASTEXITCODE -ne 0) { throw 'git archive failed' }
Expand-Archive -Path $zip -DestinationPath $baseDir -Force
Remove-Item $zip
$built = Join-Path $env:CARGO_TARGET_DIR 'release\sumi-bench.exe'
$programs = @{}
foreach ($side in @(@{ Name = 'base'; Dir = $baseDir }, @{ Name = 'head'; Dir = $root })) {
    Write-Host "Building sumi-bench ($($side.Name))"
    & cargo @cargoArgs --manifest-path (Join-Path $side.Dir 'Cargo.toml')
    if ($LASTEXITCODE -ne 0) { throw "cargo build ($($side.Name)) failed" }
    $programs[$side.Name] = Join-Path $Out "sumi-bench-$($side.Name).exe"
    Copy-Item $built $programs[$side.Name] -Force
}

# One run per filter: the old program takes a single filter, and none of
# these reaches the memory or GPU cases.
$filters = @('stroke', 'composite.tile', 'composite.full', 'composite.plain_tile',
    'composite.preview_frame', 'composite.stroke_frame', 'undo.', 'selection.',
    'canvas.', 'files.', 'pen.')
$results = @{ base = @(); head = @() }
for ($round = 1; $round -le $Rounds; $round++) {
    foreach ($name in @('base', 'head')) {
        Write-Host "Round $round of ${Rounds}: $name"
        $i = 0
        foreach ($filter in $filters) {
            $i++
            $json = Join-Path $Out "runs\$name-$round-$i.json"
            $log = Join-Path $Out "runs\$name-$round-$i"
            $p = Start-Process -FilePath $programs[$name] -NoNewWindow -Wait -PassThru `
                -ArgumentList @('--quick', '--filter', $filter, '--json', "`"$json`"") `
                -RedirectStandardOutput "$log.out.txt" -RedirectStandardError "$log.err.txt"
            if ($p.ExitCode -ne 0) {
                Get-Content "$log.err.txt" | Select-Object -Last 20 | Write-Host
                throw "sumi-bench ($name, $filter) failed"
            }
            Select-String -Path "$log.err.txt" -Pattern '^warning' | ForEach-Object { Write-Host $_.Line }
            # The previous release may not know a newer case group. This commit
            # has to answer every filter, or the guard would pass for a group
            # it never measured.
            if (Test-Path $json) { $results[$name] += $json }
            elseif ($name -eq 'head') { throw "sumi-bench wrote no results for '$filter'" }
            else { Write-Host "note: $Base has no cases for '$filter'" }
        }
    }
}

$report = Join-Path $Out 'report.md'
$previous = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
$text = & $programs['head'] --compare ($results['base'] -join ',') ($results['head'] -join ',') --limit $Limit 2>&1
$code = $LASTEXITCODE
$ErrorActionPreference = $previous
$text = @("Performance guard: $Base against $(Invoke-Git @('rev-parse', '--short', 'HEAD'))", '') + ($text | ForEach-Object { "$_" })
[IO.File]::WriteAllLines($report, [string[]]$text)
$text | Write-Host
if ($env:GITHUB_STEP_SUMMARY) { Add-Content -Path $env:GITHUB_STEP_SUMMARY -Value $text -Encoding utf8 }
exit $code
