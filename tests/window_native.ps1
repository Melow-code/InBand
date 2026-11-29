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
# Saves the window. Fails when the picture is not of the window: another size, or without content.
function Save-Window($handle, $file, $scale = 1) {
  $rect = New-Object Native+Rect
  [Native]::GetWindowRect($handle, [ref]$rect) | Out-Null
  $size = New-Object Drawing.Size ($rect.R - $rect.L), ($rect.B - $rect.T)
  if ($size.Width -ne [int](860 * $scale) -or $size.Height -ne [int](540 * $scale)) {
    throw "$file is $($size.Width)x$($size.Height)"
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
