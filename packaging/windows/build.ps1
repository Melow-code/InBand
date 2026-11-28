# Builds InBand-Setup.exe in the current directory, with Inno Setup 6.6 or later (installed with
# Chocolatey when it is missing). Signs it, and its uninstaller, as sign.ps1 does.
#
# usage: packaging/windows/build.ps1 <inband.exe> <version>
param([Parameter(Mandatory)][string]$Binary, [Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'

$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (-not (Test-Path $iscc)) {
  choco install innosetup --yes --no-progress
  if ($LASTEXITCODE -ne 0) { throw "cannot install Inno Setup: $LASTEXITCODE" }
}
$arguments = @("/DAppVersion=$Version", "/DBinary=$(Resolve-Path $Binary)", "/O$(Get-Location)")
if ($env:WINDOWS_CERTIFICATE) {
  # $q is a quote and $f the quoted file, for Inno Setup.
  $sign = "pwsh -NoProfile -File `$q$(Join-Path $PSScriptRoot 'sign.ps1')`$q `$f"
  $arguments += '/DSign', "/Sinband=$sign"
}
& $iscc @arguments (Join-Path $PSScriptRoot 'inband.iss')
if ($LASTEXITCODE -ne 0) { throw "iscc failed: $LASTEXITCODE" }
