$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$WorkspaceRoot = (Resolve-Path '..\..\..').Path
$RepoRoot = (Resolve-Path (Join-Path $WorkspaceRoot '..')).Path
$BridgeTypescript = Join-Path $WorkspaceRoot 'sdks\typescript\bridge_typescript'

Write-Output "==> sdk_test_codegen typescript (generate fixture SDKs)"
Push-Location $WorkspaceRoot
try {
    cargo run --quiet -p sdk_test_codegen -- typescript
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
finally {
    Pop-Location
}

$env:npm_config_store_dir = Join-Path $WorkspaceRoot 'target\pnpm-store'
New-Item -ItemType Directory -Force -Path $env:npm_config_store_dir | Out-Null

Write-Host '==> pnpm install at repo root'
Push-Location $RepoRoot
try {
    pnpm install
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

Write-Host '==> pnpm install in sdks/typescript/bridge_typescript'
Push-Location $BridgeTypescript
try {
    pnpm install --ignore-workspace --ignore-scripts
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

Write-Host '==> pnpm build:debug in sdks/typescript/bridge_typescript'
Push-Location $BridgeTypescript
try {
    pnpm build:debug
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

Get-ChildItem -Directory | ForEach-Object {
    $generated = Join-Path $_.FullName 'generated'
    if (Test-Path $generated) {
        Write-Host "==> pnpm install in $($_.Name)/generated"
        Push-Location $generated
        try {
            pnpm install --force --ignore-workspace --ignore-scripts
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
            pnpm update @boundaryml/baml-bridge --force --ignore-workspace --ignore-scripts
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        } finally {
            Pop-Location
        }
    }
}

if ($env:NEXTEST_ENV) {
    Add-Content -Path $env:NEXTEST_ENV -Value 'SDK_TEST_TYPESCRIPT_SETUP=1'
}
