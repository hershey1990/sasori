# Saves a PNG of one process's window (only that window, never the desktop).
param([Parameter(Mandatory)][int]$ProcessId, [Parameter(Mandatory)][string]$Path)

Add-Type -AssemblyName System.Drawing
Add-Type -Namespace Sasori -Name Win32 -MemberDefinition @'
[DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr window, IntPtr hdc, uint flags);
[DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out RECT rect);
[DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
public struct RECT { public int Left, Top, Right, Bottom; }
'@
# Without this, a scaled display reports a smaller window than it draws.
[void][Sasori.Win32]::SetProcessDpiAwarenessContext([IntPtr]-4)

$window = (Get-Process -Id $ProcessId).MainWindowHandle
if ($window -eq [IntPtr]::Zero) { throw "process $ProcessId has no window" }
$rect = New-Object Sasori.Win32+RECT
[void][Sasori.Win32]::GetWindowRect($window, [ref]$rect)
$bitmap = [System.Drawing.Bitmap]::new($rect.Right - $rect.Left, $rect.Bottom - $rect.Top)
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$hdc = $graphics.GetHdc()
# 2 = PW_RENDERFULLCONTENT, needed for GPU-drawn windows.
$ok = [Sasori.Win32]::PrintWindow($window, $hdc, 2)
$graphics.ReleaseHdc($hdc)
$graphics.Dispose()
$bitmap.Save($Path, [System.Drawing.Imaging.ImageFormat]::Png)
$bitmap.Dispose()
if (-not $ok) { throw 'PrintWindow failed' }
