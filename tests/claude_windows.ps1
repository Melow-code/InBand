# Runs the hooks of InBand in the real Claude Code on Windows, with and without Git Bash, with a mock
# of the API. For a throwaway machine (CI) only: it hides Git for a moment.
#
# usage: tests/claude_windows.ps1 <inband.exe>
param([Parameter(Mandatory)][string]$Binary)
$ErrorActionPreference = 'Stop'

$work = Join-Path ([IO.Path]::GetTempPath()) ('inband-claude-' + [Guid]::NewGuid())
New-Item -ItemType Directory $work | Out-Null
$port = 18931
$log = Join-Path $work 'requests.log'
$git = "$env:ProgramFiles\Git"
$npm = Join-Path $work 'npm'
npm install --silent --prefix $npm '@anthropic-ai/claude-code@2.1.332'
if ($LASTEXITCODE -ne 0) { throw 'cannot install Claude Code' }
$claude = Join-Path $npm 'node_modules\.bin\claude.cmd'
$mock = Start-Process node -ArgumentList "`"$(Join-Path $PSScriptRoot 'mock_messages.js')`"", $port, "`"$log`"" -PassThru -WindowStyle Hidden

# Returns whether the SessionStart hook gave its text to the model. $old writes the hook of 2.1.0.
function Test-Hook($profileDir, $old) {
  New-Item -ItemType Directory -Force (Join-Path $profileDir '.claude'), (Join-Path $profileDir 'project') | Out-Null
  $saved = @{}
  $variables = @{
    USERPROFILE = $profileDir; HOME = $profileDir; LOCALAPPDATA = (Join-Path $profileDir 'local')
    ANTHROPIC_BASE_URL = "http://127.0.0.1:$port"; ANTHROPIC_API_KEY = 'mock'
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC = '1'; DISABLE_AUTOUPDATER = '1'
  }
  foreach ($name in $variables.Keys) {
    $saved[$name] = [Environment]::GetEnvironmentVariable($name)
    [Environment]::SetEnvironmentVariable($name, $variables[$name])
  }
  # Not through SetEnvironmentVariable: PowerShell makes an empty text of $null.
  Remove-Item Env:CLAUDE_CONFIG_DIR -ErrorAction SilentlyContinue
  try {
    $installed = & $Binary install --no-service --binary (Join-Path $profileDir 'inband.exe') 2>&1
    if ($LASTEXITCODE -ne 0) { $installed | Out-Host; throw 'the install failed' }
    $settings = Join-Path $profileDir '.claude\settings.json'
    if ($old) {
      $command = '"' + (Join-Path $profileDir 'inband.exe').Replace('\', '/') + '" hook claude'
      @{ hooks = @{ SessionStart = @(@{ hooks = @(@{ type = 'command'; command = $command }) }) } } |
        ConvertTo-Json -Depth 9 | Set-Content $settings
    }
    Remove-Item $log -ErrorAction SilentlyContinue
    Push-Location (Join-Path $profileDir 'project')
    $output = & $claude -p hello --debug-file (Join-Path $work 'debug.txt') 2>&1
    Pop-Location
    if (-not (Test-Path $log)) { $output | Out-Host; throw 'Claude Code sent no request' }
    (Get-Content -Raw $log).Contains('Your inband mailbox')
  } finally {
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
  }
}
function Assert-Hook($name, $dir, $expected, $old = $false) {
  New-Item -ItemType Directory -Force $dir | Out-Null
  Copy-Item $Binary (Join-Path $dir 'inband.exe')
  $ran = Test-Hook $dir $old
  "$name`: the hook ran: $ran"
  if ($ran -ne $expected) {
    Get-Content (Join-Path $dir '.claude\settings.json') | Out-Host
    Get-Content (Join-Path $work 'debug.txt') -ErrorAction SilentlyContinue | Select-String -Pattern 'SessionStart|settings|trust|bash|shell' | Select-Object -First 40 | Out-String -Width 300 | Out-Host
    throw "FAILED: $name"
  }
}

$path = $env:PATH
try {
  Assert-Hook 'Git Bash' (Join-Path $work 'git') $true
  Assert-Hook 'Git Bash, a path with spaces' (Join-Path $work 'git a b') $true
  $env:PATH = ($path -split ';' | Where-Object { $_ -notmatch '\\Git\\|\\Git$|msys|cygwin' }) -join ';'
  Rename-Item $git "$git.hidden"
  try {
    Assert-Hook 'PowerShell' (Join-Path $work 'ps') $true
    Assert-Hook 'PowerShell, a path with spaces' (Join-Path $work 'ps a b') $true
    # The defect of 2.1.0. When this fails, Claude Code changed and the note in the code is old.
    Assert-Hook 'PowerShell, the hook of 2.1.0' (Join-Path $work 'old') $false $true
  } finally { Rename-Item "$git.hidden" $git }
} finally {
  $env:PATH = $path
  Stop-Process -Id $mock.Id -Force
}
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
'claude: OK'
