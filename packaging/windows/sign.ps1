# Signs the files with the certificate of WINDOWS_CERTIFICATE (a PFX in base64) and
# WINDOWS_CERTIFICATE_PASSWORD. Placeholder until a certificate exists: without the secret, it does
# nothing.
#
# usage: packaging/windows/sign.ps1 <file>...
param([Parameter(Mandatory, ValueFromRemainingArguments)][string[]]$Files)
$ErrorActionPreference = 'Stop'

if (-not $env:WINDOWS_CERTIFICATE) {
  'no certificate: not signed'
  exit 0
}
$signtool = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\signtool.exe" | Sort-Object FullName | Select-Object -Last 1
if (-not $signtool) { throw 'signtool is not on this machine' }
$pfx = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString() + '.pfx')
try {
  [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:WINDOWS_CERTIFICATE))
  $password = [Security.SecureString]::new()
  "$env:WINDOWS_CERTIFICATE_PASSWORD".ToCharArray() | ForEach-Object { $password.AppendChar($_) }
  $certificate = Import-PfxCertificate -FilePath $pfx -CertStoreLocation Cert:\CurrentUser\My -Password $password
} finally {
  Remove-Item -Force $pfx -ErrorAction SilentlyContinue
}
try {
  & $signtool.FullName sign /sha1 $certificate.Thumbprint /fd sha256 /tr http://timestamp.digicert.com /td sha256 @Files
  if ($LASTEXITCODE -ne 0) { throw "signtool failed: $LASTEXITCODE" }
} finally {
  # The steps that follow cannot use the key.
  Remove-Item -Force -DeleteKey "Cert:\CurrentUser\My\$($certificate.Thumbprint)"
}
