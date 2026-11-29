# Runs the hooks of InBand in the real Codex on Windows, with a mock of the API. Codex runs them in
# PowerShell. For a throwaway machine (CI) only: it uses the port of the daemon.
#
# usage: tests/codex_windows.ps1 <inband.exe>
param([Parameter(Mandatory)][string]$Binary)
$ErrorActionPreference = 'Stop'

$work = Join-Path ([IO.Path]::GetTempPath()) ('inband-codex-' + [Guid]::NewGuid())
New-Item -ItemType Directory $work | Out-Null
$port = 18932
$log = Join-Path $work 'requests.log'
$npm = Join-Path $work 'npm'
npm install --silent --prefix $npm '@openai/codex@0.172.0'
if ($LASTEXITCODE -ne 0) { throw 'cannot install Codex' }
$codex = Join-Path $npm 'node_modules\.bin\codex.cmd'
$mock = Start-Process node -ArgumentList "`"$(Join-Path $PSScriptRoot 'mock_responses.js')`"", $port, "`"$log`"" -PassThru -WindowStyle Hidden

function Wait-Port($number) {
  for ($i = 0; $i -lt 100; $i++) {
    try { [Net.Sockets.TcpClient]::new('127.0.0.1', $number).Dispose(); return } catch { Start-Sleep -Milliseconds 100 }
  }
  throw "nothing listens on port $number"
}

# Returns whether the SessionStart hook gave the mailbox to the model. $old writes the hook of 2.2.0.
function Test-Hook($profileDir, $old) {
  New-Item -ItemType Directory -Force (Join-Path $profileDir '.codex'), (Join-Path $profileDir 'project') | Out-Null
  @"
model = "mock"
model_provider = "mock"
[model_providers.mock]
name = "mock"
base_url = "http://127.0.0.1:$port/v1"
wire_api = "responses"
"@ | Set-Content (Join-Path $profileDir '.codex\config.toml')
  $saved = @{}
  $variables = @{
    # A first install with codex on the PATH failed in 2.2.0.
    PATH = "$(Split-Path $codex);$env:PATH"
    USERPROFILE = $profileDir; HOME = $profileDir; LOCALAPPDATA = (Join-Path $profileDir 'local')
    # Codex does not read USERPROFILE.
    CODEX_HOME = (Join-Path $profileDir '.codex')
  }
  foreach ($name in $variables.Keys) {
    $saved[$name] = [Environment]::GetEnvironmentVariable($name)
    [Environment]::SetEnvironmentVariable($name, $variables[$name])
  }
  $daemon = $null
  try {
    $inband = Join-Path $profileDir 'inband.exe'
    $installed = & $Binary install --no-service --binary $inband 2>&1
    if ($LASTEXITCODE -ne 0) { $installed | Out-Host; throw 'the install failed' }
    $command = (Get-Content -Raw (Join-Path $profileDir 'local\inband\config.json') | ConvertFrom-Json).wake.codex.command
    if ($command -notlike '*\codex.cmd') { throw "the wake runs $command" }
    if ($old) {
      $hooks = Join-Path $profileDir '.codex\hooks.json'
      $command = '"' + $inband.Replace('\', '/') + '" hook codex'
      @{ hooks = @{ SessionStart = @(@{ hooks = @(@{ type = 'command'; command = $command }) }) } } |
        ConvertTo-Json -Depth 9 | Set-Content $hooks
    }
    $daemon = Start-Process $inband -ArgumentList 'daemon' -PassThru -WindowStyle Hidden
    Wait-Port 7447
    Remove-Item $log -ErrorAction SilentlyContinue
    Push-Location (Join-Path $profileDir 'project')
    $script:output = $null | & $codex exec --skip-git-repo-check --dangerously-bypass-hook-trust hello 2>&1
    Pop-Location
    if (-not (Test-Path $log)) { $output | Out-Host; throw 'Codex sent no request' }
    (Get-Content -Raw $log).Contains('Your inband mailbox')
  } finally {
    if ($daemon) { Stop-Process -Id $daemon.Id -Force; $daemon.WaitForExit() }
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
  }
}
function Assert-Hook($name, $dir, $expected, $old = $false) {
  New-Item -ItemType Directory -Force $dir | Out-Null
  Copy-Item $Binary (Join-Path $dir 'inband.exe')
  $ran = Test-Hook $dir $old
  "$name`: the hook ran: $ran"
  if ($ran -ne $expected) {
    Get-Content (Join-Path $dir '.codex\hooks.json') | Out-Host
    $script:output | Out-Host
    throw "FAILED: $name"
  }
}

try {
  Wait-Port $port
  Assert-Hook 'a path without spaces' (Join-Path $work 'plain') $true
  Assert-Hook 'a path with spaces' (Join-Path $work 'a b & c') $true
  # The defect of 2.2.0. When this fails, Codex changed and the note in the code is old.
  Assert-Hook 'the hook of 2.2.0' (Join-Path $work 'old') $false $true
} finally {
  Stop-Process -Id $mock.Id -Force
}
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
'codex: OK'
