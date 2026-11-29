# Takes a screenshot of each state of the window of the setup. For a throwaway machine (CI) only.
#
# usage: powershell -File tests/window_shots.ps1 <preview setup> <preview window> <output directory> fr|en
param(
  [Parameter(Mandatory)][string]$PreviewSetup,
  [Parameter(Mandatory)][string]$PreviewWindow,
  [Parameter(Mandatory)][string]$Output,
  [Parameter(Mandatory)][ValidateSet('fr', 'en')][string]$Language
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'window_native.ps1')
New-Item -ItemType Directory -Force $Output | Out-Null
$Output = (Resolve-Path $Output).Path

'== States'
$states = 'language', 'refused', 'done-off', 'start', 'start-two', 'start-one', 'none', 'update', 'run-1', 'run-3', 'run-daemon', 'done', 'done-reopen',
  'done-ready', 'done-two', 'done-one', 'done-update', 'failed-agent', 'failed-daemon', 'failed-busy', 'failed-other'
$windowStates = 'installed', 'uninstall', 'uninstalling', 'uninstalled', 'uninstall-failed', 'uninstall-other'
function Save-State($program, $state, $theme, $scale) {
  $env:INBAND_PREVIEW = $state; $env:INBAND_PREVIEW_LANG = $Language; $env:INBAND_PREVIEW_THEME = $theme
  $env:SLINT_SCALE_FACTOR = $scale
  $env:INBAND_PREVIEW_NAMES = Join-Path $Output 'names.txt'
  $arguments = if ($program -eq $PreviewWindow) { @('--from=C:\none') } else { @('--') }
  $process = Start-Process $program -ArgumentList $arguments -PassThru
  $handle = Wait-Window $process
  # The plugs arrive, and the messages cross the line.
  Start-Sleep -Milliseconds 1900
  Save-Window $handle (Join-Path $Output "$state-$Language-$theme$(if ($scale -ne '1') { "-$([int]([double]$scale * 100))" }).png") ([double]$scale)
  if ($theme -eq 'light' -and $scale -eq '1') {
    "-- $state"
    Assert-Names $handle (Get-Content -Encoding UTF8 $env:INBAND_PREVIEW_NAMES) $state
  }
  Stop-Process -Id $process.Id -Force
  $process.WaitForExit()
}
foreach ($theme in 'light', 'dark') {
  foreach ($state in $states) { Save-State $PreviewSetup $state $theme '1' }
  foreach ($state in $windowStates) { Save-State $PreviewWindow $state $theme '1' }
}
foreach ($scale in '1.5', '2') {
  foreach ($state in 'start', 'done-reopen', 'failed-agent', 'none', 'refused') { Save-State $PreviewSetup $state 'light' $scale }
  Save-State $PreviewWindow 'uninstall' 'light' $scale
}
Remove-Item (Join-Path $Output 'names.txt')
'shots: OK'
