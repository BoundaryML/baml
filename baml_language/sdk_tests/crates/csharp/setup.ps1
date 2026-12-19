$ErrorActionPreference = "Stop"

$CrateDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$WorkspaceRoot = (Resolve-Path (Join-Path $CrateDir "../../..")).Path

Push-Location $WorkspaceRoot
try {
    cargo run --quiet -p sdk_test_codegen -- csharp
    if ($LASTEXITCODE -ne 0) {
        throw "sdk_test_codegen csharp failed with exit code $LASTEXITCODE"
    }

    cargo build -p bridge_cffi
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build -p bridge_cffi failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $WorkspaceRoot "target" }
if (-not [System.IO.Path]::IsPathRooted($TargetDir)) {
    $TargetDir = Join-Path $WorkspaceRoot $TargetDir
}
$TargetDir = [System.IO.Path]::GetFullPath($TargetDir)
$NativeLibrary = Join-Path $TargetDir "debug/bridge_cffi.dll"

$AbiProbe = Join-Path $WorkspaceRoot "sdks/csharp/bridge_csharp/tests/Baml.Bridge.AbiLifetimeProbe/Baml.Bridge.AbiLifetimeProbe.csproj"
$AbiBytecode = Join-Path $TargetDir "csharp-abi-probe.bytecode"
Push-Location $WorkspaceRoot
try {
    cargo run --quiet -p sdk_test_codegen -- emit-bytecode --fixture function_calls --out $AbiBytecode
    if ($LASTEXITCODE -ne 0) {
        throw "ABI probe bytecode generation failed with exit code $LASTEXITCODE"
    }
    dotnet build $AbiProbe --configuration Debug --nologo -p:BamlNativeProbeMode=Direct -p:NuGetAudit=false
    if ($LASTEXITCODE -ne 0) {
        throw "ABI probe build failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

Push-Location $CrateDir
try {
    dotnet build Fixtures.slnx --configuration Debug -m --nologo
    if ($LASTEXITCODE -ne 0) {
        throw "dotnet build Fixtures.slnx failed with exit code $LASTEXITCODE"
    }

    $DocConsumer = Join-Path $WorkspaceRoot "sdks/csharp/bridge_csharp/tests/Baml.Bridge.DocumentationConsumer/Baml.Bridge.DocumentationConsumer.csproj"
    $BridgeProject = Join-Path $WorkspaceRoot "sdks/csharp/bridge_csharp/src/Baml.Bridge.csproj"
    $GeneratedRoot = Join-Path $CrateDir "basic_calls/baml_sdk"
    dotnet build $DocConsumer --configuration Debug --nologo `
        "-p:BamlBridgeProjectReference=$BridgeProject" `
        "-p:BamlGeneratedSourceRoot=$GeneratedRoot"
    if ($LASTEXITCODE -ne 0) {
        throw "dotnet build Baml.Bridge.DocumentationConsumer failed with exit code $LASTEXITCODE"
    }
} finally {
    Pop-Location
}

if ($env:NEXTEST_ENV) {
    Add-Content -Path $env:NEXTEST_ENV -Value "SDK_TEST_CSHARP_SETUP=1"
    Add-Content -Path $env:NEXTEST_ENV -Value "BAML_CSHARP_ABI_PROBE_BYTECODE=$AbiBytecode"
    Add-Content -Path $env:NEXTEST_ENV -Value "BAML_BRIDGE_PATH=$NativeLibrary"
}
