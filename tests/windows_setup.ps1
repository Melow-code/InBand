# Installs, upgrades and uninstalls InBand with its Windows installer. For a throwaway machine (CI)
# only: it changes the profile of the user.
#
# usage: tests/windows_setup.ps1 <InBand-Setup.exe> <version>
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'

$app = Join-Path $env:LOCALAPPDATA 'Programs\inband'
$bin = Join-Path $app 'inband.exe'
$data = Join-Path $env:LOCALAPPDATA 'inband'
$logs = Join-Path ([IO.Path]::GetTempPath()) ('inband-' + [Guid]::NewGuid())
$apps = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$silent = '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART'
New-Item -ItemType Directory $logs | Out-Null

function Fail($message) { throw "FAILED: $message" }
function Get-Entry { Get-ChildItem $apps -ErrorAction SilentlyContinue | Get-ItemProperty | Where-Object DisplayName -eq 'InBand' }
# The exact value, %VARIABLES% included.
function Get-UserPath { (Get-Item 'HKCU:\Environment').GetValue('Path', $null, 'DoNotExpandEnvironmentNames') }
# Waits for the process only: the daemon that a setup starts stays.
function Invoke-Program($file, $arguments, $name) {
  $log = Join-Path $logs "$name.log"
  $process = Start-Process $file -ArgumentList ($arguments + "/LOG=`"$log`"") -PassThru
  if (-not $process.WaitForExit(180000)) { Get-Content $log; Fail "$name does not end" }
  if (Test-Path $log) { Get-Content $log | Out-Host }
  $process.ExitCode
}
function Assert-Daemon {
  for ($i = 0; $i -lt 20; $i++) {
    try { Invoke-WebRequest http://127.0.0.1:7447/health -UseBasicParsing -TimeoutSec 2 | Out-Null; return } catch {
      # A refusal of the daemon (no token) is an answer too.
      if ($_.Exception.Response) { return }
    }
    Start-Sleep -Milliseconds 500
  }
  Get-Content (Join-Path $data 'daemon.log') -ErrorAction SilentlyContinue | Out-Host
  Fail 'the daemon does not answer'
}
# The uninstaller runs from a copy of itself: its end is the end of its entry in the Apps list.
function Invoke-Uninstall($arguments, $name, $expectGone) {
  $code = Invoke-Program (Join-Path $app 'unins000.exe') ($silent + $arguments) $name
  for ($i = 0; $i -lt 60 -and $expectGone -and (Test-Path $app); $i++) { Start-Sleep 1 }
  $code
}
function Start-Shim {
  $info = [Diagnostics.ProcessStartInfo]::new($bin, 'shim --codex')
  $info.UseShellExecute = $false
  $info.RedirectStandardInput = $true
  $process = [Diagnostics.Process]::Start($info)
  Start-Sleep 2
  if ($process.HasExited) { Fail 'the shim does not run' }
  $process
}
# An uninstall while the shim runs fails, and another try stays possible.
function Assert-Blocked($arguments, $name) {
  if ((Invoke-Uninstall $arguments $name $false) -eq 0) { Fail 'the binary was in use' }
  Start-Sleep 5
  if (-not (Get-Entry)) { Fail 'the entry in the Apps list is gone' }
  if (-not (Test-Path $bin)) { Fail 'the binary is gone' }
  $shim.Kill()
  $shim.WaitForExit()
}

# The files of the user, before InBand.
$claude = Join-Path $env:USERPROFILE '.claude\settings.json'
$codexHooks = Join-Path $env:USERPROFILE '.codex\hooks.json'
$codex = Join-Path $env:USERPROFILE '.codex\config.toml'
$before = @{
  $claude = '{"model": "opus", "n": 1.50}'
  $codexHooks = "{`r`n`t`"hooks`": { `"Stop`": [] }`r`n}"
  $codex = "# mine`nmodel = `"o4`"`n"
}
foreach ($file in $before.Keys) {
  if (Test-Path $file) { Fail "$file exists: this machine is in use" }
  New-Item -ItemType Directory -Force (Split-Path $file) | Out-Null
  [IO.File]::WriteAllText($file, $before[$file])
}
# The Path of the user, before InBand. Each text must come back byte for byte, and with its kind.
$pathOfMachine = Get-UserPath
function Get-PathKind { if ($null -ne (Get-UserPath)) { [string](Get-Item 'HKCU:\Environment').GetValueKind('Path') } }
function Set-PathBefore($text, $kind) {
  if ($null -eq $text) { Remove-ItemProperty 'HKCU:\Environment' Path -ErrorAction SilentlyContinue }
  else { New-ItemProperty 'HKCU:\Environment' Path -Value $text -PropertyType $kind -Force | Out-Null }
  $script:pathBefore = $text
  $script:kindBefore = $kind
  if ((Get-UserPath) -cne $text -or (Get-PathKind) -ne $kind) { Fail "cannot set the Path: $(Get-PathKind) $(Get-UserPath)" }
}
function Assert-Clean {
  if (Test-Path $app) { Get-ChildItem -Recurse $app | Out-Host; Fail "$app stays" }
  if (Get-Entry) { Fail 'the entry in the Apps list stays' }
  if ((Get-ItemProperty $runKey).inband) { Fail 'the Run key stays' }
  $path = Get-UserPath
  if ($path -cne $pathBefore -or (Get-PathKind) -ne $kindBefore) { Fail "Path is [$(Get-PathKind) $path], was [$kindBefore $pathBefore]" }
  if (Get-Process inband -ErrorAction SilentlyContinue) { Fail 'a process stays' }
  foreach ($file in $before.Keys) {
    if ([IO.File]::ReadAllText($file) -cne $before[$file]) { Get-Content $file | Out-Host; Fail "$file is not as before" }
    if (Test-Path "$file.bak") { Fail "$file.bak stays" }
  }
  foreach ($dir in '.claude', '.codex') {
    $left = Get-ChildItem (Join-Path $env:USERPROFILE $dir) -Recurse -File | Where-Object { $before.Keys -notcontains $_.FullName }
    if ($left) { Fail "files stay: $($left.FullName)" }
  }
}

'== Install'
Set-PathBefore '%USERPROFILE%\AppData\Local\Microsoft\WindowsApps;' 'ExpandString'
if ((Invoke-Program $Setup $silent 'install') -ne 0) { Fail 'the setup failed' }
if ((& $bin --version) -ne "inband $Version") { Fail 'wrong version' }
$entry = Get-Entry
if ($entry.DisplayVersion -ne $Version) { Fail "the Apps list has version $($entry.DisplayVersion)" }
if (-not (Get-ItemProperty $runKey).inband) { Fail 'no Run key' }
if ((Get-UserPath) -cne "$pathBefore;$app") { Fail "not on the Path: $(Get-UserPath)" }
if (-not (Get-Content -Raw $claude).Contains('Programs/inband/inband.exe')) { Fail 'no hook in Claude Code' }
Assert-Daemon
$tokens = Get-Content -Raw (Join-Path $data 'tokens.env')

'== Upgrade while a shim runs, and the daemon of another data directory'
$shim = Start-Shim
$otherData = Join-Path $logs 'other'
New-Item -ItemType Directory $otherData | Out-Null
(Get-Content -Raw (Join-Path $data 'config.json')) -replace '7447', '17447' | Set-Content (Join-Path $otherData 'config.json')
Copy-Item (Join-Path $data 'tokens.env') $otherData
$env:INBAND_HOME = $otherData
$other = Start-Process $bin -ArgumentList 'daemon' -PassThru -WindowStyle Hidden
Remove-Item Env:INBAND_HOME
Start-Sleep 3
if ($other.HasExited) { Fail 'the other daemon does not run' }
if ((Invoke-Program $Setup $silent 'upgrade') -ne 0) { Fail 'the upgrade failed' }
if ($shim.HasExited) { Fail 'the upgrade stopped the shim' }
if ($other.HasExited) { Fail 'the upgrade stopped the daemon of another data directory' }
$otherStart = $other.StartTime
$other.Kill()
$other.WaitForExit()
$ours = @(Get-Process inband | Where-Object Id -ne $shim.Id)
if ($ours.Count -ne 1 -or $ours[0].StartTime -lt $otherStart) { $ours | Out-Host; Fail 'the daemon did not restart' }
if (-not (Test-Path (Join-Path $app 'inband.old'))) { Fail 'the shim does not keep the old binary' }
if (@((Get-UserPath) -split ';' | Where-Object { $_ -eq $app }).Count -ne 1) { Fail "Path: $(Get-UserPath)" }
if (@(Get-Entry).Count -ne 1) { Fail 'two entries in the Apps list' }
Assert-Daemon

'== A second upgrade while the shim holds the old binary: a clear failure, nothing changes'
if ((Invoke-Program $Setup $silent 'blocked-upgrade') -eq 0) { Fail 'the old binary was in use' }
if (-not (Test-Path $bin)) { Fail 'the binary is gone' }

'== Uninstall while the shim runs the old binary'
Assert-Blocked @() 'blocked-uninstall'

'== Uninstall, the data stays'
if ((Invoke-Uninstall @() 'uninstall' $true) -ne 0) { Fail 'the uninstall failed' }
Assert-Clean
if ((Get-Content -Raw (Join-Path $data 'tokens.env')) -cne $tokens) { Fail 'the tokens are not kept' }

'== Install again, then uninstall with the data. The Path is empty'
Set-PathBefore '' 'String'
if ((Invoke-Program $Setup $silent 'reinstall') -ne 0) { Fail 'the setup failed' }
Assert-Daemon
if ((Get-Content -Raw (Join-Path $data 'tokens.env')) -cne $tokens) { Fail 'the tokens changed' }
$shim = Start-Shim
Assert-Blocked @('/PURGE=1') 'blocked-purge'
if ((Invoke-Uninstall @('/PURGE=1') 'purge' $true) -ne 0) { Fail 'the uninstall failed' }
Assert-Clean
if (Test-Path $data) { Get-ChildItem $data | Out-Host; Fail "$data stays" }

'== A failed step: the setup says so, and the uninstall still works'
Set-PathBefore ';;C:\a b;;C:\c\;;' 'String'
[IO.File]::WriteAllText($claude, '{')
if ((Invoke-Program $Setup $silent 'failed-step') -ne 10) { Fail 'not the exit code 10' }
[IO.File]::WriteAllText($claude, $before[$claude])
if ((Invoke-Uninstall @('/PURGE=1') 'last-uninstall' $true) -ne 0) { Fail 'the uninstall failed' }
Assert-Clean
if (Test-Path $data) { Fail "$data stays" }

'== A user without a Path'
Set-PathBefore $null $null
if ((Invoke-Program $Setup $silent 'no-path') -ne 0) { Fail 'the setup failed' }
if ((Get-UserPath) -cne $app) { Fail "not on the Path: $(Get-UserPath)" }
if ((Invoke-Uninstall @('/PURGE=1') 'no-path-uninstall' $true) -ne 0) { Fail 'the uninstall failed' }
Assert-Clean
if ($null -ne $pathOfMachine) { Set-PathBefore $pathOfMachine 'ExpandString' }
Remove-Item -Recurse $logs
'setup: OK'
