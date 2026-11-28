# Installs Inno Setup when this machine has none, at one version. Chocolatey checks the SHA-256 that
# the package gives for the installer of Inno Setup. It runs without the secrets of the signature.
$ErrorActionPreference = 'Stop'

$version = '6.7.1'
if (Test-Path "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe") {
  'Inno Setup is on this machine'
  exit 0
}
choco install innosetup --version=$version --require-checksums --yes --no-progress
if ($LASTEXITCODE -ne 0) { throw "cannot install Inno Setup ${version}: $LASTEXITCODE" }
