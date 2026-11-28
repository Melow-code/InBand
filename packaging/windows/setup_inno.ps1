# Installs Inno Setup at one version, also when this machine has another one. Chocolatey checks the
# SHA-256 that the package gives for the installer of Inno Setup. It runs without the secrets of the
# signature.
$ErrorActionPreference = 'Stop'

$version = '6.7.1'
function Get-InnoVersion {
  # The files of Inno Setup do not all have its version.
  $key = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1'
  (Get-ItemProperty $key -ErrorAction SilentlyContinue).DisplayVersion
}

$before = Get-InnoVersion
if ($before -eq $version) {
  "Inno Setup $version is on this machine"
  exit 0
}
if ($before) { "Inno Setup $before is on this machine, replaced with $version" }
choco install innosetup --version=$version --force --allow-downgrade --require-checksums --yes --no-progress
if ($LASTEXITCODE -ne 0) { throw "cannot install Inno Setup ${version}: $LASTEXITCODE" }
$after = Get-InnoVersion
if ($after -ne $version) { throw "Inno Setup is $after, not $version" }
