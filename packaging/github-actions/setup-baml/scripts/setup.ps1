$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$InstallerUrl = "https://pkg.boundaryml.com/install.ps1"
# Later steps get the official manifest source explicitly: wrapper 0.3 rejects an
# empty BAML_MANIFEST_BASE_URL instead of treating it as unset.
$ManifestBaseUrl = "https://pkg.boundaryml.com/manifest/v1"
$Helper = Join-Path $env:GITHUB_ACTION_PATH "lib/wrapper-output.mjs"
$BinDir = Join-Path $env:BAML_HOME "bin"
$Wrapper = Join-Path $BinDir "baml.exe"
$TempRoot = if ($env:RUNNER_TEMP) { $env:RUNNER_TEMP } else { [System.IO.Path]::GetTempPath() }
$Temp = Join-Path $TempRoot ("setup-baml-" + [System.Guid]::NewGuid())
$Installer = Join-Path $Temp "install.ps1"

Remove-Item Env:BAML_MANIFEST_BASE_URL -ErrorAction SilentlyContinue
Remove-Item Env:BAML_TOOLCHAIN -ErrorAction SilentlyContinue

New-Item -ItemType Directory -Path $Temp | Out-Null
try {
  Invoke-WebRequest -Uri $InstallerUrl -OutFile $Installer -UseBasicParsing
  $global:LASTEXITCODE = 0
  & $Installer -WrapperOnly -NoModifyPath -Yes
  if ($LASTEXITCODE -ne 0) {
    throw "setup-baml: official installer failed with exit code $LASTEXITCODE"
  }

  $Requested = if ($env:INPUT_TOOLCHAIN) { $env:INPUT_TOOLCHAIN } else { "" }
  $VersionOverride = ""
  if ($Requested) {
    $Selector = ($Requested | & node $Helper "validate-selector").Trim()
    if ($LASTEXITCODE -ne 0) {
      throw "setup-baml: invalid toolchain input"
    }
    $VersionOverride = $Selector
    $env:BAML_TOOLCHAIN = $VersionOverride
  } else {
    $ListOutput = (& $Wrapper toolchain list | Out-String)
    if ($LASTEXITCODE -ne 0) {
      throw "setup-baml: the BAML wrapper could not inspect the active selector"
    }
    Write-Host $ListOutput.TrimEnd()
    $Selector = ($ListOutput | & node $Helper "selector").Trim()
    if ($LASTEXITCODE -ne 0) {
      throw "setup-baml: the BAML wrapper could not resolve the active selector"
    }
  }

  & $Wrapper toolchain use --global $Selector
  if ($LASTEXITCODE -ne 0) {
    throw "setup-baml: BAML toolchain installation failed with exit code $LASTEXITCODE"
  }
  $VersionOutput = (& $Wrapper --version | Out-String)
  if ($LASTEXITCODE -ne 0) {
    throw "setup-baml: the BAML wrapper could not report its version"
  }
  Write-Host $VersionOutput.TrimEnd()
  $Version = ($VersionOutput | & node $Helper "version").Trim()
  if ($LASTEXITCODE -ne 0) {
    throw "setup-baml: the BAML wrapper did not report a concrete version"
  }
  $ToolchainPath = Join-Path $env:BAML_HOME "toolchains/$Version/bin/baml-cli.exe"

  if (-not (Test-Path -LiteralPath $Wrapper -PathType Leaf) -or -not (Test-Path -LiteralPath $ToolchainPath -PathType Leaf)) {
    throw "setup-baml: wrapper or resolved toolchain binary is missing"
  }

  $BinDir | Out-File -FilePath $env:GITHUB_PATH -Encoding utf8 -Append
  "BAML_HOME=$($env:BAML_HOME)" | Out-File -FilePath $env:GITHUB_ENV -Encoding utf8 -Append
  "BAML_TOOLCHAIN=$VersionOverride" | Out-File -FilePath $env:GITHUB_ENV -Encoding utf8 -Append
  "BAML_MANIFEST_BASE_URL=$ManifestBaseUrl" | Out-File -FilePath $env:GITHUB_ENV -Encoding utf8 -Append
  "version=$Version" | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append
  "path=$Wrapper" | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append
  "toolchain-path=$ToolchainPath" | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append

  $Project = if ($env:INPUT_PROJECT) { $env:INPUT_PROJECT } else { "." }
  $RustProfileInput = if ($env:INPUT_RUST_PROFILE) { $env:INPUT_RUST_PROFILE } else { "" }
  if ($RustProfileInput) {
    $RustProfileInput = ($RustProfileInput | & node $Helper "validate-rust-profile").Trim()
    if ($LASTEXITCODE -ne 0) {
      throw "setup-baml: invalid rust-profile input"
    }
  }
  $CacheRust = if ($env:INPUT_CACHE_RUST) { $env:INPUT_CACHE_RUST } else { "true" }
  $RustDetected = $false
  if ($CacheRust -ne "false") {
    $RustArgs = @("--project-dir", $Project, "__rust-info")
    if ($RustProfileInput) {
      $RustArgs += @("--rust-profile", $RustProfileInput)
    }
    $PrevErrorAction = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    $RustJson = (& $Wrapper @RustArgs 2>$null | Out-String)
    $RustExit = $LASTEXITCODE
    $global:LASTEXITCODE = 0
    $ErrorActionPreference = $PrevErrorAction
    if ($RustExit -eq 0 -and $RustJson.Trim()) {
      $RustOutputs = ($RustJson | & node $Helper "rust-info" | Out-String)
      if ($LASTEXITCODE -ne 0) {
        throw "setup-baml: could not parse baml __rust-info output"
      }
      $RustOutputs.TrimEnd() | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append
      $RustDetected = $true
    }
  }
  if (-not $RustDetected) {
    $FallbackProfile = if ($RustProfileInput) { $RustProfileInput } else { "release" }
    "needs-rust=false" | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append
    "rust-version=" | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append
    "rust-profile=$FallbackProfile" | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append
    "rust-target-dir=" | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append
    "rust-lockfile-hash=unlocked" | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append
  }
} finally {
  Remove-Item -LiteralPath $Temp -Recurse -Force -ErrorAction SilentlyContinue
}
