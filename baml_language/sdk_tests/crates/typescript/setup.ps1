# Native TypeScript (Node) sdk-test setup - Windows.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$WorkspaceRoot = (Resolve-Path '..\..\..').Path

if (($env:BAML_RUNTIME_LIB_PREBUILT -ne '1') -and (-not $env:BAML_BOUNDARY_LIB)) {
    Write-Host '==> building baml-cli, bex2_boundary (library), and std_* staticlibs'
    Push-Location $WorkspaceRoot
    try {
        cargo build -p baml_cli --bin baml-cli `
            -p std_core -p std_env -p std_io -p std_sys -p std_process `
            -p std_fs -p std_net -p std_http -p std_ws -p std_json `
            -p std_time -p std_random -p std_regex -p std_crypto -p std_csv `
            -p std_toml -p std_url -p std_yaml -p std_glob -p std_archive -p std_sap
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        cargo build -p bex2_boundary --features library
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } finally {
        Pop-Location
    }
}

Write-Host '==> sdk_test_codegen typescript'
Push-Location $WorkspaceRoot
try {
    cargo run --quiet -p sdk_test_codegen -- typescript
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

$env:npm_config_store_dir = Join-Path $WorkspaceRoot 'target\pnpm-store'
New-Item -ItemType Directory -Force -Path $env:npm_config_store_dir | Out-Null

foreach ($fixture in @('docstrings_etc', 'function_calls', 'type_shapes', 'unsupported_only')) {
    $generated = Join-Path $fixture 'generated'
    if (Test-Path $generated) {
        Write-Host "==> pnpm install in $fixture/generated"
        Push-Location $generated
        try {
            pnpm install --ignore-workspace --ignore-scripts --no-frozen-lockfile
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        } finally {
            Pop-Location
        }
    }
}

if ($env:NEXTEST_ENV) {
    Add-Content -Path $env:NEXTEST_ENV -Value 'SDK_TEST_TYPESCRIPT_SETUP=1'
}
