# Uninstalls Sasori for the current user. Installed by the Sasori setup.
$ErrorActionPreference = "SilentlyContinue"
$dir = Split-Path -Parent $MyInvocation.MyCommand.Path

if (Get-Process -Name Sasori -ErrorAction SilentlyContinue) {
    Add-Type -AssemblyName PresentationFramework
    [void][System.Windows.MessageBox]::Show("Close Sasori before uninstalling.", "Sasori")
    exit 1
}

foreach ($folder in @([Environment]::GetFolderPath("Programs"), [Environment]::GetFolderPath("DesktopDirectory"))) {
    if ([string]::IsNullOrWhiteSpace($folder)) { continue }
    $shortcut = Join-Path $folder "Sasori.lnk"
    if (Test-Path -LiteralPath $shortcut) { Remove-Item -LiteralPath $shortcut -Force }
}
Remove-Item -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Sasori" -Recurse -Force

# The script itself lives inside the folder it removes, so let cmd clean up after exit.
Start-Process -FilePath "cmd.exe" -ArgumentList "/c", "timeout /t 1 /nobreak >nul & rmdir /s /q `"$dir`"" -WindowStyle Hidden
Write-Host "Sasori was uninstalled."
