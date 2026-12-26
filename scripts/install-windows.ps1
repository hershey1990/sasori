# Builds this checkout and installs Sasori for the current Windows user:
# %LOCALAPPDATA%\Programs\Sasori and a Start menu shortcut.
function Install-SasoriFiles($Binary, $Destination) {
    $ErrorActionPreference = "Stop"
    $Destination = [IO.Path]::GetFullPath($Destination)
    $stage = "$Destination.install-$([guid]::NewGuid().ToString('N'))"
    $backup = "$Destination.old-$([guid]::NewGuid().ToString('N'))"
    $installed = $false
    try {
        New-Item -ItemType Directory -Path $stage -Force | Out-Null
        Copy-Item -LiteralPath $Binary -Destination "$stage\Sasori.exe"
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

# Dot-sourcing exposes only the file operation for isolated installer tests.
if ($MyInvocation.InvocationName -eq '.') { return }
$ErrorActionPreference = "Stop"
if ($env:OS -ne "Windows_NT") { throw "This installer requires Windows." }

Push-Location "$PSScriptRoot\.."
try {
    cargo build --release --locked --target-dir target
    if ($LASTEXITCODE) { throw "Sasori build failed (exit $LASTEXITCODE)." }
    $dir = Join-Path $env:LOCALAPPDATA "Programs\Sasori"
    Install-SasoriFiles "target\release\sasori.exe" $dir
} finally {
    Pop-Location
}

$menuDir = [Environment]::GetFolderPath("Programs")
New-Item -ItemType Directory -Path $menuDir -Force | Out-Null
$menu = Join-Path $menuDir "Sasori.lnk"
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($menu)
$link.TargetPath = Join-Path $dir "Sasori.exe"
$link.WorkingDirectory = $env:USERPROFILE
$link.Description = "Sasori, a desktop front-end for herdr-core"
$link.IconLocation = "$(Join-Path $dir 'Sasori.exe'),0"
$link.Save()
Write-Host "Installed Sasori at $dir. Quit and reopen Sasori to use the new build."
