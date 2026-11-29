# Takes screenshots of the window of the setup, and runs a real install and uninstall in it with the
# keyboard. For a throwaway machine (CI) only: it changes the profile of the user.
#
# usage: powershell -File tests/window_shots.ps1 <InBand-Setup.exe> <preview setup> <preview window> <output directory>
param(
  [Parameter(Mandatory)][string]$Setup,
  [Parameter(Mandatory)][string]$PreviewSetup,
  [Parameter(Mandatory)][string]$PreviewWindow,
  [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force $Output | Out-Null
$Output = (Resolve-Path $Output).Path
try { Set-DisplayResolution -Width 1920 -Height 1080 -Force | Out-Null } catch { "no display change: $_" }
Add-Type -AssemblyName System.Windows.Forms, System.Drawing, UIAutomationClient, UIAutomationTypes
Add-Type @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class Native {
  [StructLayout(LayoutKind.Sequential)] public struct Rect { public int L, T, R, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr window);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr window);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr window, out uint id);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassName(IntPtr window, StringBuilder text, int size);
  public delegate bool Each(IntPtr window, IntPtr data);
  [DllImport("user32.dll")] public static extern bool EnumWindows(Each each, IntPtr data);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr window, StringBuilder text, int size);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr window, uint message, IntPtr a, IntPtr b);
  // The window of a process: winit has other, small ones.
  public static IntPtr Of(int process) {
    var found = IntPtr.Zero;
    EnumWindows(delegate (IntPtr w, IntPtr d) {
      uint id; GetWindowThreadProcessId(w, out id);
      var name = new StringBuilder(99); GetWindowText(w, name, 99);
      if (id == process && IsWindowVisible(w) && name.ToString() == "InBand") { found = w; return false; }
      return true; }, IntPtr.Zero);
    return found;
  }
  [DllImport("user32.dll")] public static extern bool SystemParametersInfo(uint action, uint a, IntPtr b, uint c);
  public static string Consoles() {
    var found = new StringBuilder();
    EnumWindows(delegate (IntPtr w, IntPtr d) {
      var name = new StringBuilder(200); GetClassName(w, name, 200);
      if (IsWindowVisible(w) && (name.ToString() == "ConsoleWindowClass" || name.ToString() == "CASCADIA_HOSTING_WINDOW_CLASS"))
        { uint id; GetWindowThreadProcessId(w, out id); found.Append(id + " "); }
      return true; }, IntPtr.Zero);
    return found.ToString();
  }
}
'@
[Native]::SetProcessDPIAware() | Out-Null
# The server has its animations off, and the window honours that: on, as on the PC of a user.
[Native]::SystemParametersInfo(0x1043, 0, 1, 0) | Out-Null
"screen: $([System.Windows.Forms.Screen]::PrimaryScreen.Bounds)"

function Wait-Window($process) {
  for ($i = 0; $i -lt 1500; $i++) {
    if ($process.HasExited) { throw "the window ended: $($process.ExitCode)" }
    $handle = [Native]::Of($process.Id)
    if ($handle -ne 0) { return $handle }
    Start-Sleep -Milliseconds 10
  }
  throw 'no window'
}
function Save-Window($handle, $file) {
  $rect = New-Object Native+Rect
  [Native]::GetWindowRect($handle, [ref]$rect) | Out-Null
  $size = New-Object Drawing.Size ($rect.R - $rect.L), ($rect.B - $rect.T)
  $bitmap = New-Object Drawing.Bitmap $size.Width, $size.Height
  $graphics = [Drawing.Graphics]::FromImage($bitmap)
  $graphics.CopyFromScreen($rect.L, $rect.T, 0, 0, $size)
  $bitmap.Save($file, [Drawing.Imaging.ImageFormat]::Png)
  $graphics.Dispose(); $bitmap.Dispose()
  $size
}
function Get-Names($handle) {
  $element = [Windows.Automation.AutomationElement]::FromHandle($handle)
  $element.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition) | ForEach-Object {
    "$($_.Current.ControlType.ProgrammaticName -replace 'ControlType.', ''): $($_.Current.Name)"
  }
}
[System.Windows.Forms.Cursor]::Position = New-Object Drawing.Point 2, 2

'== States'
$states = 'language', 'start', 'start-two', 'start-one', 'none', 'update', 'run-1', 'run-3', 'run-daemon', 'done', 'done-reopen',
  'done-ready', 'done-two', 'done-one', 'done-update', 'failed-agent', 'failed-daemon', 'failed-busy', 'failed-other'
$windowStates = 'installed', 'uninstall', 'uninstalling', 'uninstalled', 'uninstall-failed'
function Save-State($program, $state, $language, $theme, $scale) {
  $env:INBAND_PREVIEW = $state; $env:INBAND_PREVIEW_LANG = $language; $env:INBAND_PREVIEW_THEME = $theme
  $env:SLINT_SCALE_FACTOR = $scale
  $arguments = if ($program -eq $PreviewWindow) { @('--from=C:\none') } else { @('--') }
  $process = Start-Process $program -ArgumentList $arguments -PassThru
  $handle = Wait-Window $process
  # The plugs arrive, and the messages cross the line.
  Start-Sleep -Milliseconds 1900
  $size = Save-Window $handle (Join-Path $Output "$state-$language-$theme$(if ($scale -ne '1') { "-$([int]([double]$scale * 100))" }).png")
  if ($theme -eq 'light' -and $scale -eq '1') { "-- $state $language $($size.Width)x$($size.Height)"; Get-Names $handle }
  Stop-Process -Id $process.Id -Force
  $process.WaitForExit()
}
foreach ($language in 'fr', 'en') {
  foreach ($theme in 'light', 'dark') {
    foreach ($state in $states) { Save-State $PreviewSetup $state $language $theme '1' }
    foreach ($state in $windowStates) { Save-State $PreviewWindow $state $language $theme '1' }
  }
}
foreach ($scale in '1.5', '2') {
  foreach ($state in 'start', 'done-reopen', 'failed-agent', 'none') { Save-State $PreviewSetup $state 'fr' 'light' $scale }
  Save-State $PreviewWindow 'uninstall' 'fr' 'light' $scale
}
Remove-Item Env:INBAND_PREVIEW, Env:INBAND_PREVIEW_LANG, Env:INBAND_PREVIEW_THEME, Env:SLINT_SCALE_FACTOR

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
    Save-Window $handle (Join-Path $frames ('{0}-{1:d4}.png' -f $name, $number)) | Out-Null
    $number++
    $now = [Native]::Consoles()
    if ($now -ne $before) { $consoles += "[$now]" }
    if ($number % 5 -eq 0 -and (Get-Names $handle) -contains "Button: $button") { break }
    Start-Sleep -Milliseconds 60
  }
  "$name`: $number frames, $($clock.ElapsedMilliseconds) ms, console windows: '$consoles'"
  if ($consoles) { throw 'a console window was visible' }
  for ($i = 0; $i -lt 30; $i++) {
    Save-Window $handle (Join-Path $frames ('{0}-{1:d4}.png' -f $name, $number)) | Out-Null
    $number++
    Start-Sleep -Milliseconds 60
  }
}
$process = Start-Process $Setup -PassThru
$handle = Wait-Window $process
[Native]::SetForegroundWindow($handle) | Out-Null
Start-Sleep -Milliseconds 800
[System.Windows.Forms.SendKeys]::SendWait('{ENTER}')
Save-Frames $handle 'install' 'Finish' 60
Get-Names $handle
if ((Get-Names $handle) -notcontains 'Button: Finish') { Get-Content "$env:TEMP\InBand Setup.txt" -Tail 80; throw 'the install did not finish' }
Save-Window $handle (Join-Path $Output 'real-done.png') | Out-Null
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
for ($i = 0; $i -lt 100 -and -not ($window = Get-Process 'InBand-window-*' -ErrorAction SilentlyContinue); $i++) { Start-Sleep -Milliseconds 100 }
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
