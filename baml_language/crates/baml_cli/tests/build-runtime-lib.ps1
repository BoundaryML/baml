# Build the native static runtime (`bex2_runtime.lib`) and all 20 per-capability
# stdlib archives (`std_*.lib`) in one unified Cargo invocation before nextest
# runs the `pack_native_e2e` cases in separate processes. Mirrors `build-pack-host.ps1`.
# Always enables `bex2_runtime/entry,bex2_runtime/checks` to match `cranelift_e2e`.

$ErrorActionPreference = "Stop"

if ($env:BAML_RUNTIME_LIB_PREBUILT -eq "1") {
    Write-Host "==> using bex2_runtime and std_* staticlibs from the outer Cargo build"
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

$pkgs = @(
    "-p", "bex2_runtime",
    "-p", "bex2_boundary",
    "-p", "baml_native_compiler",
    "-p", "std_core",
    "-p", "std_env",
    "-p", "std_io",
    "-p", "std_sys",
    "-p", "std_process",
    "-p", "std_fs",
    "-p", "std_net",
    "-p", "std_http",
    "-p", "std_ws",
    "-p", "std_json",
    "-p", "std_time",
    "-p", "std_random",
    "-p", "std_regex",
    "-p", "std_crypto",
    "-p", "std_csv",
    "-p", "std_toml",
    "-p", "std_url",
    "-p", "std_yaml",
    "-p", "std_glob",
    "-p", "std_archive",
    "-p", "std_sap"
)

$built = $false
if (Test-Path (Join-Path $targetDir "debug\baml-cli.exe")) {
    Write-Host "==> cargo build -p bex2_runtime -p bex2_boundary -p std_* --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library (nextest pack_native_e2e setup)"
    cargo build @pkgs --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build -p bex2_runtime -p bex2_boundary -p std_* failed with exit code $LASTEXITCODE"
    }
    $built = $true
}
if (Test-Path (Join-Path $targetDir "release\baml-cli.exe")) {
    Write-Host "==> cargo build --release -p bex2_runtime -p bex2_boundary -p std_* --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library (nextest pack_native_e2e setup)"
    cargo build --release @pkgs --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release -p bex2_runtime -p bex2_boundary -p std_* failed with exit code $LASTEXITCODE"
    }
    $built = $true
}
if (Test-Path (Join-Path $targetDir "fasttest\baml-cli.exe")) {
    Write-Host "==> cargo build --profile fasttest -p bex2_runtime -p bex2_boundary -p std_* --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library (nextest pack_native_e2e setup)"
    cargo build --profile fasttest @pkgs --features bex2_runtime/entry,bex2_runtime/checks,bex2_boundary/library
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --profile fasttest -p bex2_runtime -p bex2_boundary -p std_* failed with exit code $LASTEXITCODE"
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
