# Builds InBand-Engine.exe in the current directory, with Inno Setup 6.6 or later (setup_inno.ps1
# installs it). Signs it, and its uninstaller, as sign.ps1 does: Inno Setup runs sign.ps1 while it
# builds, so this is a signing step. It downloads nothing. window.ps1 makes InBand-Setup.exe of it.
#
# usage: packaging/windows/build.ps1 <inband.exe> <inband-window.exe> <version>
param(
  [Parameter(Mandatory)][string]$Binary,
  [Parameter(Mandatory)][string]$Window,
  [Parameter(Mandatory)][string]$Version
)
$ErrorActionPreference = 'Stop'

$iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
if (-not (Test-Path $iscc)) { throw 'Inno Setup is not on this machine: run setup_inno.ps1' }
$arguments = @("/DAppVersion=$Version", "/DBinary=$(Resolve-Path $Binary)", "/DWindow=$(Resolve-Path $Window)", "/O$(Get-Location)")
if ($env:WINDOWS_CERTIFICATE) {
  # $q is a quote and $f the quoted file, for Inno Setup.
  $sign = "pwsh -NoProfile -File `$q$(Join-Path $PSScriptRoot 'sign.ps1')`$q `$f"
  $arguments += '/DSign', "/Sinband=$sign"
}
& $iscc @arguments (Join-Path $PSScriptRoot 'inband.iss')
if ($LASTEXITCODE -ne 0) { throw "iscc failed: $LASTEXITCODE" }
