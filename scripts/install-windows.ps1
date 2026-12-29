# Builds this checkout and installs Sasori for the current Windows user:
# %LOCALAPPDATA%\Programs\Sasori and a Start menu shortcut.
function Install-SasoriFiles($Binary, $Helper, $Destination, $Core = "") {
    $ErrorActionPreference = "Stop"
    $Destination = [IO.Path]::GetFullPath($Destination)
    $stage = "$Destination.install-$([guid]::NewGuid().ToString('N'))"
    $backup = "$Destination.old-$([guid]::NewGuid().ToString('N'))"
    $installed = $false
    try {
        New-Item -ItemType Directory -Path $stage -Force | Out-Null
        Copy-Item -LiteralPath $Binary -Destination "$stage\Sasori.exe"
        Copy-Item -LiteralPath $Helper -Destination "$stage\sasori-agent-hook.exe"
        if (-not [string]::IsNullOrWhiteSpace($Core) -and (Test-Path -LiteralPath $Core)) {
            Copy-Item -LiteralPath $Core -Destination "$stage\herdr-core.exe"
        }
        foreach ($name in @("LICENSE", "THIRD-PARTY-NOTICES")) {
            $file = Join-Path "$PSScriptRoot\.." $name
            if (Test-Path -LiteralPath $file) { Copy-Item -LiteralPath $file -Destination $stage }
        }
        # Renaming the folder leaves an already running app alive.
        if (Test-Path -LiteralPath $Destination) {
            Rename-Item -LiteralPath $Destination -NewName (Split-Path $backup -Leaf)
        }
        try {
            Rename-Item -LiteralPath $stage -NewName (Split-Path $Destination -Leaf)
        } catch {
            $installError = $_
            if (Test-Path -LiteralPath $backup) {
                try {
                    Rename-Item -LiteralPath $backup -NewName (Split-Path $Destination -Leaf)
                } catch {
                    throw "Installation failed: $installError. Could not restore the previous build at ${backup}: $_"
                }
            }
            throw $installError
        }
        $installed = $true
    } finally {
        if (Test-Path -LiteralPath $stage) {
            Remove-Item -LiteralPath $stage -Recurse -Force
        }
        if ($installed -and (Test-Path -LiteralPath $backup)) {
            try { Remove-Item -LiteralPath $backup -Recurse -Force }
            catch { Write-Warning "Previous build remains at $backup. Remove it after quitting Sasori." }
        }
    }
}

function Update-ShellIcon($Path) {
    if (-not ('Sasori.ShellNotify' -as [type])) {
        Add-Type -Namespace Sasori -Name ShellNotify -MemberDefinition @"
[DllImport("shell32.dll", CharSet=CharSet.Unicode)]
public static extern void SHChangeNotify(uint wEventId, uint uFlags, string dwItem1, string dwItem2);
[DllImport("shell32.dll")]
public static extern void SHChangeNotify(uint wEventId, uint uFlags, IntPtr dwItem1, IntPtr dwItem2);
"@
    }
    # Explorer caches taskbar and shortcut icons by path; tell it the icon changed.
    [Sasori.ShellNotify]::SHChangeNotify(0x00002000, 0x0005, $Path, $null)
    [Sasori.ShellNotify]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)
}

# Dot-sourcing exposes only the file operation for isolated installer tests.
if ($MyInvocation.InvocationName -eq '.') { return }
$ErrorActionPreference = "Stop"
if ($env:OS -ne "Windows_NT") { throw "This installer requires Windows." }

Push-Location "$PSScriptRoot\.."
try {
    cargo build --release --locked --target-dir target
    if ($LASTEXITCODE) { throw "Sasori build failed (exit $LASTEXITCODE)." }
    $dir = Join-Path $env:LOCALAPPDATA "Programs\Sasori"
    $helper = "target\release\sasori-agent-hook.exe"
    if (-not (Test-Path -LiteralPath $helper)) { throw "Missing agent hook helper at $helper." }
    $core = ".dev\herdr-core\target\release\herdr-core.exe"
    if (-not (Test-Path -LiteralPath $core)) { $core = "" }
    Install-SasoriFiles "target\release\sasori.exe" $helper $dir $core
    Update-ShellIcon (Join-Path $dir "Sasori.exe")
} finally {
    Pop-Location
}

$menuDir = [Environment]::GetFolderPath("Programs")
New-Item -ItemType Directory -Path $menuDir -Force | Out-Null
foreach ($shortcutDir in @($menuDir, [Environment]::GetFolderPath("Desktop"))) {
    if ([string]::IsNullOrWhiteSpace($shortcutDir)) { continue }
    New-Item -ItemType Directory -Path $shortcutDir -Force | Out-Null
    $menu = Join-Path $shortcutDir "Sasori.lnk"
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($menu)
    $link.TargetPath = Join-Path $dir "Sasori.exe"
    $link.WorkingDirectory = $env:USERPROFILE
    $link.Description = "Sasori, a desktop front-end for herdr-core"
    $link.IconLocation = "$(Join-Path $dir 'Sasori.exe'),0"
    $link.Save()
    Update-ShellIcon $menu
}
Write-Host "Installed Sasori at $dir. Quit and reopen Sasori to use the new build."
