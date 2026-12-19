$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..\..\..')

Write-Host "==> cargo build -p bridge_cffi (engine cdylib for baml_bridge tests)"
cargo build -p bridge_cffi
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
