# Build the native static runtime (`baml_runtime.lib`) once before nextest runs
# the `pack_native_e2e` cases in separate processes. Mirrors `build-pack-host.ps1`.
# Always enables `--features entry,checks` to match `cranelift_e2e`.

$ErrorActionPreference = "Stop"

if ($env:BAML_RUNTIME_LIB_PREBUILT -eq "1") {
    Write-Host "==> using baml_runtime staticlib from the outer Cargo build"
    exit 0
}

$workspaceRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path
Set-Location $workspaceRoot

if ($env:CARGO_TARGET_DIR) {
    if ([System.IO.Path]::IsPathRooted($env:CARGO_TARGET_DIR)) {
        $targetDir = $env:CARGO_TARGET_DIR
    } else {
        $targetDir = Join-Path $workspaceRoot $env:CARGO_TARGET_DIR
    }
} else {
    $targetDir = Join-Path $workspaceRoot "target"
}

$built = $false
if (Test-Path (Join-Path $targetDir "debug\baml-cli.exe")) {
    Write-Host "==> cargo build -p baml_runtime --features entry,checks (nextest pack_native_e2e setup)"
    cargo build -p baml_runtime --features entry,checks
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build -p baml_runtime failed with exit code $LASTEXITCODE"
    }
    $built = $true
}
if (Test-Path (Join-Path $targetDir "release\baml-cli.exe")) {
    Write-Host "==> cargo build -p baml_runtime --release --features entry,checks (nextest pack_native_e2e setup)"
    cargo build -p baml_runtime --release --features entry,checks
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build -p baml_runtime --release failed with exit code $LASTEXITCODE"
    }
    $built = $true
}
if (Test-Path (Join-Path $targetDir "fasttest\baml-cli.exe")) {
    Write-Host "==> cargo build --profile fasttest -p baml_runtime --features entry,checks (nextest pack_native_e2e setup)"
    cargo build --profile fasttest -p baml_runtime --features entry,checks
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --profile fasttest -p baml_runtime failed with exit code $LASTEXITCODE"
    }
    $built = $true
}

if (-not $built) {
    Write-Host "==> no standard-profile baml-cli.exe found under $targetDir; deferring to test fallback"
    exit 0
}
if (-not $env:NEXTEST_ENV) {
    throw "nextest did not provide NEXTEST_ENV"
}

Add-Content -LiteralPath $env:NEXTEST_ENV -Value "BAML_RUNTIME_LIB_PREBUILT=1"
