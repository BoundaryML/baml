# Native Go sdk-test setup - Windows.
$ErrorActionPreference = 'Stop'

$scriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$workspaceRoot = (Resolve-Path (Join-Path $scriptDir '../../..')).Path

if (($env:BAML_RUNTIME_LIB_PREBUILT -ne '1') -and (-not $env:BAML_BOUNDARY_LIB)) {
    Write-Host '==> building baml-cli, bex2_boundary (library), and std_* staticlibs'
    Push-Location $workspaceRoot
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

$go = 'go'
if (Get-Command mise -ErrorAction SilentlyContinue) {
    $go = (& mise which go).Trim()
    $env:PATH = "$(Split-Path -Parent $go);$env:PATH"
}

Write-Host '==> sdk_test_codegen go'
Push-Location $workspaceRoot
try {
    cargo run --quiet -p sdk_test_codegen -- go
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

foreach ($fixture in @('docstrings_etc', 'function_calls', 'type_shapes', 'unsupported_only', 'native_edges', 'package_edges')) {
    $generated = Join-Path (Join-Path $scriptDir $fixture) 'generated'
    if (Test-Path $generated) {
        Push-Location $generated
        try {
            Remove-Item Env:GOROOT -ErrorAction SilentlyContinue
            & $go mod tidy
            if ($LASTEXITCODE -ne 0) {
                throw "go mod tidy failed in $generated"
            }
        } finally {
            Pop-Location
        }
    }
}

if ($env:NEXTEST_ENV) {
    Add-Content -Path $env:NEXTEST_ENV -Value 'SDK_TEST_GO_SETUP=1'
}
