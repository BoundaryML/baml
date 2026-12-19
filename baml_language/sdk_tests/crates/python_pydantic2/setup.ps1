$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$WorkspaceRoot = (Resolve-Path '..\..\..').Path
$SdkPy = Join-Path $WorkspaceRoot 'sdks\python'

$env:UV_CACHE_DIR = Join-Path $WorkspaceRoot 'target\uv-cache'
New-Item -ItemType Directory -Force -Path $env:UV_CACHE_DIR | Out-Null

Write-Host "==> sdk_test_codegen python_pydantic2 (generate fixture SDKs)"
Push-Location $WorkspaceRoot
try {
    cargo run --quiet -p sdk_test_codegen -- python_pydantic2
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
finally {
    Pop-Location
}

$UvBin = 'uv'
if (-not (Get-Command uv -ErrorAction SilentlyContinue)) {
    $UvBin = (mise which uv).Trim()
}

$SdkPyVenv = Join-Path $SdkPy '.venv'
$MaturinExe = Join-Path $SdkPyVenv 'Scripts\maturin.exe'
$WheelDir = Join-Path $WorkspaceRoot 'target\wheels'
New-Item -ItemType Directory -Force -Path $WheelDir | Out-Null
Write-Host "==> uv sync (dev) in $SdkPy"
Push-Location $SdkPy
try {
    $env:UV_PROJECT_ENVIRONMENT = $SdkPyVenv
    & $UvBin sync --group dev --no-install-project
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}
Write-Host '==> maturin build (shared baml_bridge wheel)'
Push-Location $SdkPy
try {
    $env:VIRTUAL_ENV = $SdkPyVenv
    & $MaturinExe build --out $WheelDir
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

if (-not $env:UV_FIND_LINKS) { $env:UV_FIND_LINKS = $WheelDir }
Get-ChildItem -Directory | ForEach-Object {
    $generated = Join-Path $_.FullName 'generated'
    if (Test-Path $generated) {
        $pyproject = Join-Path $generated 'pyproject.toml'
        $lines = Get-Content $pyproject
        $out = New-Object System.Collections.Generic.List[string]
        $skip = $false
        foreach ($line in $lines) {
            if ($line -match '^\[tool\.uv\.sources\]$') {
                $skip = $true
                continue
            }
            if ($skip) {
                if ($line -match '^\s*$') { $skip = $false }
                continue
            }
            $out.Add($line)
        }
        Set-Content -Path $pyproject -Value $out

        Write-Host "==> uv sync in $($_.Name)/generated"
        Push-Location $generated
        try {
            & $UvBin sync
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        } finally {
            Pop-Location
        }
    }
}

if ($env:NEXTEST_ENV) {
    Add-Content -Path $env:NEXTEST_ENV -Value 'SDK_TEST_PYTHON_PYDANTIC2_SETUP=1'
}
