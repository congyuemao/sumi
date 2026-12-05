<#
Build the Windows release package: dist/sumi-<version>/,
dist/sumi-<version>-windows-x64.zip and the MCP bundle
dist/sumi-<version>-windows-x64.mcpb (sumi-mcp.exe with a manifest that MCP
clients install with one click; scripts/make_mcpb.py).

    powershell -NoProfile -ExecutionPolicy Bypass -File scripts/package.ps1 [-Offline] [-SkipBuild]

-Offline    pass --offline to cargo (local rehearsal without network).
-SkipBuild  reuse the programs already in target/package/release.
-WriteBuildEnv <file>
            only append the build's RUSTFLAGS and CARGO_TARGET_DIR to <file>
            as NAME=value lines, then stop. CI writes them to $GITHUB_ENV so
            its test step compiles with the same flags into the same target
            directory, and the package build after it reuses that work.

The GitHub Actions workflow (.github/workflows/build.yml) runs this same
script, so a local run is a rehearsal of the CI build.

The build uses its own target directory (target/package) because the
--remap-path-prefix flags below would otherwise force a full rebuild of the
everyday target directory. The flags replace the checkout and Cargo home
paths in panic messages and crash-log backtraces with fixed names, so no
local path of the build machine ends up in the shipped programs.
#>
param(
    [switch]$Offline,
    [switch]$SkipBuild,
    [string]$WriteBuildEnv
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

function Invoke-Checked {
    param([string]$Exe, [string[]]$Arguments)
    & $Exe @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Exe $($Arguments -join ' ') failed (exit $LASTEXITCODE)" }
}

# The workspace version, from the [workspace.package] table.
$cargoToml = Get-Content (Join-Path $root 'Cargo.toml') -Raw
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
    throw 'no version in [workspace.package] of Cargo.toml'
}
$version = $Matches[1]
$name = "sumi-$version"
Write-Host "packaging $name"

$targetDir = Join-Path $root 'target/package'
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$rustFlags = "--remap-path-prefix=$root=sumi --remap-path-prefix=$cargoHome=cargo"
if ($WriteBuildEnv) {
    # UTF-8 without a byte order mark, which a GitHub env file must not have.
    [IO.File]::AppendAllText($WriteBuildEnv,
        "RUSTFLAGS=$rustFlags`nCARGO_TARGET_DIR=$targetDir`n", (New-Object Text.UTF8Encoding $false))
    Write-Host "build settings written to $WriteBuildEnv"
    exit 0
}

$python = if (Get-Command python -ErrorAction SilentlyContinue) { 'python' } else { 'py' }

# The license texts shown in the About window must match Cargo.lock.
Invoke-Checked $python @('-I', 'scripts/third_party_licenses.py', '--check-embed')

if (-not $SkipBuild) {
    $env:RUSTFLAGS = $rustFlags
    $env:CARGO_TARGET_DIR = $targetDir
    $cargoArgs = @('build', '--release', '--locked', '-p', 'sumi-app', '-p', 'sumi-mcp')
    if ($Offline) { $cargoArgs += '--offline' }
    try {
        Invoke-Checked 'cargo' $cargoArgs
    } finally {
        Remove-Item Env:RUSTFLAGS, Env:CARGO_TARGET_DIR -ErrorAction SilentlyContinue
    }
}

$dist = Join-Path $root 'dist'
$stage = Join-Path $dist $name
$zip = Join-Path $dist "$name-windows-x64.zip"
$mcpb = Join-Path $dist "$name-windows-x64.mcpb"
# Never replace an existing package: it may be a build someone is testing.
# Bump the version, or move the old package away first.
foreach ($old in $stage, $zip, $mcpb) {
    if (Test-Path $old) { throw "$old already exists; bump the version or move it away first" }
}
New-Item -ItemType Directory -Force $stage | Out-Null

foreach ($exe in 'sumi.exe', 'sumi-mcp.exe') {
    Copy-Item (Join-Path $targetDir "release/$exe") $stage
}
foreach ($doc in 'README.md', 'README.zh-CN.md', 'CHANGELOG.md', 'CHANGELOG.zh-CN.md',
                 'LICENSE', 'THIRD-PARTY-NOTICES.md') {
    Copy-Item (Join-Path $root $doc) $stage
}
Copy-Item (Join-Path $root 'guide') (Join-Path $stage 'guide') -Recurse
# The README pictures (demo GIF, paintings) stay on GitHub: they would add
# megabytes to the download, and the guide pages do not use them.
Remove-Item (Join-Path $stage 'guide/images') -Recurse

# Every crate compiled into the programs must have its license text.
Invoke-Checked $python @('-I', 'scripts/third_party_licenses.py',
    (Join-Path $stage 'THIRD-PARTY-LICENSES.txt'), '--check')

# No build-machine path may remain in the programs.
foreach ($exe in 'sumi.exe', 'sumi-mcp.exe') {
    $bytes = [IO.File]::ReadAllBytes((Join-Path $stage $exe))
    $text = [Text.Encoding]::ASCII.GetString($bytes)
    foreach ($leak in @($root, $root.Replace('\', '/'), $env:USERPROFILE)) {
        if ($leak -and $text.IndexOf($leak, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw "$exe contains the build path '$leak'"
        }
    }
}

# Compress-Archive in Windows PowerShell writes '\' into entry names, which
# the zip format does not allow (other unzip tools then make files named
# "sumi-1.0.0\guide\mcp.md"); write the entries with '/'.
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($file in Get-ChildItem $stage -Recurse -File) {
        $entry = $file.FullName.Substring($dist.Length + 1).Replace('\', '/')
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
            $archive, $file.FullName, $entry, [IO.Compression.CompressionLevel]::Optimal)
    }
} finally {
    $archive.Dispose()
}
$size = (Get-Item $zip).Length
Write-Host "wrote $zip ($size bytes)"

# The MCP bundle: built from the same staged files, after their checks.
Invoke-Checked $python @('-I', 'scripts/make_mcpb.py', $stage, $version, $mcpb)
