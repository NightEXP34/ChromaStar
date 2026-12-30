# Build and bundle the Windows release artifacts for the Evol P15 check bundle.
$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

foreach ($tool in @('cargo', 'rustc')) {
    $cmd = Get-Command $tool -ErrorAction SilentlyContinue
    if (-not $cmd) {
        throw "$tool not found on PATH. Install Rust from https://rustup.rs and re-run."
    }
    Write-Host ("{0}: {1}" -f $tool, (& $tool --version))
}

Write-Host 'Running cargo test --workspace...'
cargo test --workspace
if ($LASTEXITCODE -ne 0) { throw "cargo test failed with exit code $LASTEXITCODE" }

Write-Host 'Running cargo build --release --workspace...'
cargo build --release --workspace
if ($LASTEXITCODE -ne 0) { throw "cargo build failed with exit code $LASTEXITCODE" }

$Dist = Join-Path $Root 'dist\windows-check-bundle'
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

$Artifacts = @(
    'target\release\chromastar-svc.exe',
    'target\release\chromastar-cli.exe',
    'boards\evol-p15.json',
    'scripts\windows-system-checker.ps1'
)

foreach ($rel in $Artifacts) {
    $src = Join-Path $Root $rel
    if (-not (Test-Path $src)) { throw "Missing artifact: $rel" }
    Copy-Item -Force $src $Dist
    if ($rel -like '*.exe') {
        $kb = [math]::Round((Get-Item $src).Length / 1KB, 1)
        Write-Host ("{0}: {1} KB" -f (Split-Path $rel -Leaf), $kb)
    } else {
        Write-Host ("Copied: {0}" -f $rel)
    }
}

Write-Host ("Bundle ready at " + $Dist)
