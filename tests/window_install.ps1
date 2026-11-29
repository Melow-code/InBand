# Installs and uninstalls InBand in the window of the setup, with the keyboard. For a throwaway
# machine (CI) only: it changes the profile of the user.
#
# usage: powershell -File tests/window_install.ps1 <InBand-Setup.exe> <output directory>
param([Parameter(Mandatory)][string]$Setup, [Parameter(Mandatory)][string]$Output)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'window_native.ps1')
New-Item -ItemType Directory -Force $Output | Out-Null
$Output = (Resolve-Path $Output).Path

'== Size and start time'
"$((Get-Item $Setup).Length) bytes"
for ($i = 0; $i -lt 5; $i++) {
  $clock = [Diagnostics.Stopwatch]::StartNew()
  $process = Start-Process $Setup -PassThru
  Wait-Window $process | Out-Null
  "window after $($clock.ElapsedMilliseconds) ms, $([int]($process.WorkingSet64 / 1MB)) MB"
  Start-Sleep -Milliseconds 300
  Stop-Process -Id $process.Id -Force
  $process.WaitForExit()
}

'== A real install, with the keyboard'
foreach ($dir in '.claude', '.codex', '.config\opencode') { New-Item -ItemType Directory -Force (Join-Path $env:USERPROFILE $dir) | Out-Null }
$frames = Join-Path $Output 'frames'
New-Item -ItemType Directory $frames | Out-Null
$before = [Native]::Consoles()
# Takes a frame each 100 ms until the main button has the name, or the time ends.
function Save-Frames($handle, $name, $button, $seconds) {
  $consoles = ''
  $clock = [Diagnostics.Stopwatch]::StartNew()
  $number = 0
  while ($clock.Elapsed.TotalSeconds -lt $seconds) {
    Save-Window $handle (Join-Path $frames ('{0}-{1:d4}.png' -f $name, $number))
    $number++
    $now = [Native]::Consoles()
    if ($now -ne $before) { $consoles += "[$now]" }
    if ($number % 5 -eq 0 -and (Get-Names $handle) -contains "Button: $button") { break }
    Start-Sleep -Milliseconds 60
  }
  "$name`: $number frames, $($clock.ElapsedMilliseconds) ms, console windows: '$consoles'"
  if ($consoles) { throw 'a console window was visible' }
  for ($i = 0; $i -lt 30; $i++) {
    Save-Window $handle (Join-Path $frames ('{0}-{1:d4}.png' -f $name, $number))
    $number++
    Start-Sleep -Milliseconds 60
  }
}
$process = Start-Process $Setup -PassThru
$handle = Wait-Window $process
[Native]::SetForegroundWindow($handle) | Out-Null
Start-Sleep -Milliseconds 800
# Started with the rights of an administrator, the window asks first.
if ((Get-Names $handle) -contains 'Button: Continue') { [System.Windows.Forms.SendKeys]::SendWait('{TAB}{ENTER}'); Start-Sleep -Milliseconds 500 }
[System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
Save-Frames $handle 'install' 'Finish' 60
Get-Names $handle
if ((Get-Names $handle) -notcontains 'Button: Finish') { Get-Content "$env:TEMP\InBand Setup.txt" -Tail 80; throw 'the install did not finish' }
Save-Window $handle (Join-Path $Output 'real-done.png')
[System.Windows.Forms.SendKeys]::SendWait('{TAB}')
Start-Sleep -Milliseconds 300
Save-Window $handle (Join-Path $Output 'real-focus.png') | Out-Null
[System.Windows.Forms.SendKeys]::SendWait('+{TAB}{ENTER}')
if (-not $process.WaitForExit(5000)) { throw 'the window does not close' }
$app = Join-Path $env:LOCALAPPDATA 'Programs\inband'
if (Get-ChildItem $env:TEMP -Filter 'InBand-*' | Where-Object PSIsContainer) { throw 'a temporary directory stays' }
$link = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\InBand.lnk'
if (-not (Test-Path $link)) { throw 'no Start menu entry' }

'== Closed in the middle: the install goes on'
$process = Start-Process $Setup -PassThru
$handle = Wait-Window $process
[Native]::SetForegroundWindow($handle) | Out-Null
Start-Sleep -Milliseconds 800
if ((Get-Names $handle) -contains 'Button: Continue') { [System.Windows.Forms.SendKeys]::SendWait('{TAB}{ENTER}'); Start-Sleep -Milliseconds 500 }
Remove-Item (Join-Path $env:USERPROFILE '.claude\commands\solo.md')
[System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
Start-Sleep -Milliseconds 500
[Native]::PostMessage($handle, 0x10, 0, 0) | Out-Null
if (-not $process.WaitForExit(60000)) { throw 'it does not end' }
if (-not (Test-Path (Join-Path $env:USERPROFILE '.claude\commands\solo.md'))) { throw 'the install did not go on' }

'== A real uninstall, from the list of applications'
$entry = Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' | Get-ItemProperty | Where-Object DisplayName -eq 'InBand'
"$($entry.UninstallString) | $($entry.QuietUninstallString)"
cmd /c "start `"`" $($entry.UninstallString)"
for ($i = 0; $i -lt 100 -and -not ($window = Get-Process 'InBand-window' -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Milliseconds 100 }
if (-not $window) { throw 'no uninstall window' }
$handle = Wait-Window $window
[Native]::SetForegroundWindow($handle) | Out-Null
Start-Sleep -Milliseconds 800
Get-Names $handle
[System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
Save-Frames $handle 'uninstall' 'Close' 90
Get-Names $handle
Save-Window $handle (Join-Path $Output 'real-uninstalled.png') | Out-Null
[System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
if (-not $window.WaitForExit(5000)) { throw 'the uninstall window does not close' }
Start-Sleep 6
if (Test-Path $app) { Get-ChildItem $app; throw "$app stays" }
if (Test-Path $link) { throw 'the Start menu entry stays' }
$left = Get-ChildItem $env:TEMP -Filter 'InBand-*'
if ($left) { $left; throw 'temporary files stay' }
if (-not (Test-Path (Join-Path $env:LOCALAPPDATA 'inband\tokens.env'))) { throw 'the data is gone' }
Remove-Item -Recurse -Force (Join-Path $env:LOCALAPPDATA 'inband')
'window: OK'
