$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$WorkspaceRoot = (Resolve-Path '..\..\..').Path

Push-Location $WorkspaceRoot
try {
    Write-Host "==> sdk_test_codegen rust (generate fixture crates)"
    cargo run --quiet -p sdk_test_codegen -- rust
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    Write-Host "==> cargo build -p bridge_cffi (engine cdylib)"
    cargo build -p bridge_cffi
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

$env:CARGO_TARGET_DIR = Join-Path $WorkspaceRoot 'target\sdk-rust-target'
New-Item -ItemType Directory -Force -Path $env:CARGO_TARGET_DIR | Out-Null

Get-ChildItem -Directory | ForEach-Object {
    $generated = Join-Path $_.FullName 'generated'
    if (Test-Path $generated) {
        $manifest = Join-Path $generated 'Cargo.toml'
        if (-not (Test-Path $manifest)) {
            Write-Host "==> skipping $($_.Name)/generated (no Cargo.toml - codegen failed?)"
            return
        }
        Write-Host "==> cargo test --no-run --all-features in $($_.Name)/generated"
        Push-Location $generated
        try {
            cargo test --no-run --manifest-path Cargo.toml --all-features
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        } finally {
            Pop-Location
        }
    }
}

if ($env:NEXTEST_ENV) {
    Add-Content -Path $env:NEXTEST_ENV -Value 'SDK_TEST_RUST_SETUP=1'
}
