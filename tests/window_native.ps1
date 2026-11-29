# What window_shots.ps1 and window_install.ps1 share: the windows, the pictures and the names for a
# screen reader. For a throwaway machine (CI) only: it changes the display.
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
# Saves the window. Fails when the picture is not of the window: another size, or without content, and
# when the window is not fully inside the work area of its screen, without the taskbar.
function Save-Window($handle, $file, [double]$scale = 1) {
  $rect = New-Object Native+Rect
  [Native]::GetWindowRect($handle, [ref]$rect) | Out-Null
  $size = New-Object Drawing.Size ($rect.R - $rect.L), ($rect.B - $rect.T)
  $work = [System.Windows.Forms.Screen]::FromHandle($handle).WorkingArea
  if ($rect.L -lt $work.Left -or $rect.T -lt $work.Top -or $rect.R -gt $work.Right -or $rect.B -gt $work.Bottom) {
    throw "$file is not inside the work area $work`: $($rect.L),$($rect.T) to $($rect.R),$($rect.B)"
  }
  # As setup/src/fit.rs: 860x540, smaller when the work area has no room for it and a margin of 16.
  $zoom = [Math]::Min(1.0, [Math]::Min(($work.Width / $scale - 32) / 860, ($work.Height / $scale - 32) / 540))
  $width = 860 * $scale * $zoom; $height = 540 * $scale * $zoom
  if ([Math]::Abs($size.Width - $width) -gt 2 -or [Math]::Abs($size.Height - $height) -gt 2) {
    throw "$file is $($size.Width)x$($size.Height), not ${width}x$height"
  }
  $bitmap = New-Object Drawing.Bitmap $size.Width, $size.Height
  $graphics = [Drawing.Graphics]::FromImage($bitmap)
  $graphics.CopyFromScreen($rect.L, $rect.T, 0, 0, $size)
  $bitmap.Save($file, [Drawing.Imaging.ImageFormat]::Png)
  # The pink is always there, and the words give many more colors.
  $colors = @{}
  $pink = 0
  for ($x = 4; $x -lt $size.Width; $x += 9) {
    for ($y = 4; $y -lt $size.Height; $y += 9) {
      $color = $bitmap.GetPixel($x, $y)
      $colors[$color.ToArgb()] = 1
      if ($color.R -eq 0xde -and $color.G -eq 0x20 -and $color.B -eq 0x7a) { $pink++ }
    }
  }
  $graphics.Dispose(); $bitmap.Dispose()
  if ($colors.Count -lt 8 -or $pink -lt 500) { throw "$file is blank: $($colors.Count) colors, $pink of the pink" }
}
function Get-Names($handle) {
  $element = [Windows.Automation.AutomationElement]::FromHandle($handle)
  $element.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition) | ForEach-Object {
    "$($_.Current.ControlType.ProgrammaticName -replace 'ControlType.', ''): $($_.Current.Name)"
  }
}
[System.Windows.Forms.Cursor]::Position = New-Object Drawing.Point 2, 2
# Compares the tree of UI Automation with the names that the window must have. $names has one
# `kind: name` on each line, the controls in the order of the keyboard.
function Assert-Names($handle, $names, $state) {
  $found = @(Get-Names $handle)
  foreach ($name in $names) {
    if ($found -notcontains $name.Replace('\n', "`n")) { $found; throw "$state`: no `"$name`"" }
  }
  $extra = $found | Where-Object { $_ -match '^(Button|CheckBox|Image): ' -and $names -notcontains $_ }
  if ($extra) { throw "$state`: not expected: $extra" }
  # The controls of the window itself are not in the order of the keyboard, as in other windows.
  $own = @($names | Where-Object { $_ -match '^Button: ' } | Select-Object -Last 2)
  $controls = @($names | Where-Object { $_ -match '^(Button|CheckBox): ' -and $own -notcontains $_ })
  if (-not $controls) { return }
  # The first button has the focus. The check box is before it, so it comes last.
  $order = @($controls -match '^Button') + @($controls -match '^CheckBox')
  [Native]::SetForegroundWindow($handle) | Out-Null
  for ($i = 0; $i -le $order.Count; $i++) {
    $expected = $order[$i % $order.Count]
    for ($try = 0; $try -lt 20; $try++) {
      $focused = [Windows.Automation.AutomationElement]::FocusedElement.Current
      $now = "$($focused.ControlType.ProgrammaticName -replace 'ControlType.', ''): $($focused.Name)"
      if ($now -eq $expected) { break }
      Start-Sleep -Milliseconds 50
    }
    if ($now -ne $expected) { throw "$state`: the focus is on `"$now`", not on `"$expected`"" }
    if ($i -lt $order.Count) { [System.Windows.Forms.SendKeys]::SendWait('{TAB}') }
  }
}
