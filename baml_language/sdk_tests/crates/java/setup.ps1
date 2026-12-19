$ErrorActionPreference = "Stop"

Set-Location $PSScriptRoot

$WorkspaceRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path

Write-Output "==> sdk_test_codegen java (generate fixture SDKs)"
Push-Location $WorkspaceRoot
try {
    cargo run --quiet -p sdk_test_codegen -- java
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}
finally {
    Pop-Location
}

$env:GRADLE_USER_HOME = Join-Path $WorkspaceRoot "target\gradle-home"
New-Item -ItemType Directory -Force -Path $env:GRADLE_USER_HOME | Out-Null

$GradleExe = $null
$GradlePrefix = @()
if (Get-Command gradle -ErrorAction SilentlyContinue) {
    $GradleExe = "gradle"
} elseif (Get-Command mise -ErrorAction SilentlyContinue) {
    $GradleExe = "mise"
    $GradlePrefix = @("exec", "--", "gradle")
} else {
    Write-Warning "gradle not found on PATH (or via mise); sdk_test_java tests will fail once un-ignored"
}

Write-Host "==> cargo build -p bridge_java (native bridge library)"
Push-Location $WorkspaceRoot
try {
    cargo build -p bridge_java
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    Pop-Location
}

if ($GradleExe) {
    Write-Host "==> gradle jar (baml_bridge runtime library)"
    $GradleArgs = $GradlePrefix + @("-p", (Join-Path $WorkspaceRoot "sdks\java\baml_bridge"), "jar")
    & $GradleExe @GradleArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

if ($env:NEXTEST_ENV) {
    Add-Content -Path $env:NEXTEST_ENV -Value "SDK_TEST_JAVA_SETUP=1"
}
