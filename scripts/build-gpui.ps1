[CmdletBinding()]
param(
    [switch]$DebugBuild,
    [switch]$SkipTests,
    [switch]$Loopback,
    [ValidateRange(1,32)][int]$Sessions = 22,
    [switch]$Compare,
    [switch]$Run
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$project = Join-Path $root 'gpui/Cargo.toml'
$profile = if ($DebugBuild) { 'debug' } else { 'release' }
$flags = @('--manifest-path', $project, '--locked')
if (-not $DebugBuild) { $flags += '--release' }
Push-Location $root
try {
    cargo build @flags
    if ($LASTEXITCODE) { throw 'GPUI build failed' }
    $metadata = cargo metadata --format-version 1 --manifest-path $project --no-deps --locked | ConvertFrom-Json
    if ($LASTEXITCODE) { throw 'Cargo metadata failed' }
    $binary = Join-Path $metadata.target_directory "$profile/nexssh-gpui.exe"
    if (-not $SkipTests) {
        cargo test @flags
        if ($LASTEXITCODE) { throw 'GPUI unit tests failed' }
        # Dispatch keyboard input through an actual rendered GPUI window.
        & $binary --smoke | Out-Host
        if ($LASTEXITCODE) { throw "GPUI smoke test failed ($LASTEXITCODE)" }
    }
    if ($Loopback) {
        python gpui/tests/loopback.py $binary $Sessions
        if ($LASTEXITCODE) { throw 'SSH loopback test failed' }
    }
    if ($Compare) {
        cargo build --locked -p nexssh-slint --features slint/mcp
        if ($LASTEXITCODE) { throw 'Reference build failed' }
        python gpui/tests/visual.py --gpui $binary
        if ($LASTEXITCODE) { throw 'Window comparison failed' }
        python gpui/tests/profile_ui.py --gpui $binary
        if ($LASTEXITCODE) { throw 'Preference and tab restoration checks failed' }
    }
    Write-Output $binary
    if ($Run) { & $binary }
} finally {
    Pop-Location
}
