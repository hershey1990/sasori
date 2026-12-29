# Builds Windows release artifacts for one architecture:
#   Sasori-<version>-windows-<arch>-setup.exe    (installer, embeds payload)
#   Sasori-<version>-windows-<arch>-portable.zip
# plus .sha256 files. Bundles sasori-agent-hook.exe and herdr-core.
param(
    [ValidateSet("arm64", "x64")]
    [string]$Target = "arm64",
    [string]$Core = "",
    [string]$Output = "dist",
    [switch]$SkipBuild,
    [switch]$SkipCore
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
. "$PSScriptRoot\env-windows.ps1"

function Get-Sha256([string]$Path) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $stream = [System.IO.File]::OpenRead($Path)
    try {
        (($sha.ComputeHash($stream) | ForEach-Object { $_.ToString('x2') }) -join '')
    } finally {
        $stream.Dispose()
        $sha.Dispose()
    }
}

$triple = switch ($Target) {
    "arm64" { "aarch64-pc-windows-msvc" }
    "x64" { "x86_64-pc-windows-msvc" }
}
$hostLine = (& rustc -vV | Select-String -Pattern '^host: ').Line
$hostTriple = $hostLine.Substring(6).Trim()
$useTarget = $triple -ne $hostTriple
$targetArgs = if ($useTarget) { @("--target", $triple) } else { @() }
$binaryDir = if ($useTarget) { "target\$triple\release" } else { "target\release" }

if ($useTarget) {
    $installed = (& rustup target list --installed) -split "`r?`n"
    if ($installed -notcontains $triple) { throw "Rust target $triple is not installed. Run: rustup target add $triple" }
    $winget = if ($Target -eq "x64") { "x64" } else { "arm64" }
    $sdkRoot = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
    $sdkRc = Get-ChildItem "$sdkRoot\*\$winget\rc.exe" -ErrorAction SilentlyContinue | Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
    $links = Get-ChildItem "${env:ProgramFiles(x86)}\Microsoft Visual Studio\2022\BuildTools\VC\Tools\MSVC\*\bin\*\*\link.exe" -ErrorAction SilentlyContinue | Where-Object { $_.Directory.Name -eq $winget -and $_.Directory.Parent.Name -like "Host*" }
    $hostArch = $env:PROCESSOR_ARCHITECTURE.ToLower()
    $link = $links | Where-Object { $_.Directory.Parent.Name -eq "Host$hostArch" } | Select-Object -First 1
    if (-not $link) { $link = $links | Select-Object -First 1 }
    if ($sdkRc) {
        $env:Path = "$($sdkRc.DirectoryName);$env:Path"
        $fxc = Join-Path $sdkRc.DirectoryName "fxc.exe"
        if (Test-Path -LiteralPath $fxc) { $env:GPUI_FXC_PATH = $fxc }
    }
    if ($link) { $env:Path = "$($link.DirectoryName);$env:Path" }
    if (-not $sdkRc -or -not $link) { Write-Warning "Cross-compiling $Target without found rc.exe/link.exe; the build may fail." }
}

if (-not $SkipBuild) {
    & cargo build --locked --release @targetArgs
    if ($LASTEXITCODE -ne 0) { throw "Sasori release build failed (exit $LASTEXITCODE)." }
}

$app = Join-Path $binaryDir "sasori.exe"
$helper = Join-Path $binaryDir "sasori-agent-hook.exe"
if (-not (Test-Path -LiteralPath $app)) { throw "Missing $app." }
if (-not (Test-Path -LiteralPath $helper)) { throw "Missing $helper." }
$versionOutput = (& $app --version | Out-String).Trim()
$version = ($versionOutput -replace '^sasori\s+', '').Trim()
if (-not $version) { throw "Could not read Sasori version." }

$coreBinary = $Core
if (-not $coreBinary) {
    $candidates = @(".dev\herdr-core\target\$triple\release\herdr-core.exe", "target\$triple\release\herdr-core.exe")
    if (-not $useTarget) {
        $candidates += @(".dev\herdr-core\target\release\herdr-core.exe", "target\release\herdr-core.exe")
    }
    $candidates += @("$env:LOCALAPPDATA\Programs\herdr-core\herdr-core.exe", "$env:LOCALAPPDATA\Programs\herdr-core\hc.exe")
    $coreBinary = $candidates | Where-Object { Test-Path -LiteralPath $_ } | Select-Object -First 1
}
if (-not $SkipCore -and -not $coreBinary) { throw "No herdr-core release binary found for $Target. Pass -Core <herdr-core.exe>." }

$dist = Join-Path $root $Output
New-Item -ItemType Directory -Force $dist | Out-Null
$work = Join-Path $env:TEMP "sasori-package-$Target-$([guid]::NewGuid().ToString('N'))"
$stage = Join-Path $work "payload"
$build = Join-Path $work "installer"
New-Item -ItemType Directory -Force $stage, $build | Out-Null

try {
    Copy-Item $app (Join-Path $stage "Sasori.exe")
    Copy-Item $helper (Join-Path $stage "sasori-agent-hook.exe")
    if ($coreBinary) { Copy-Item $coreBinary (Join-Path $stage "herdr-core.exe") }
    foreach ($file in @("LICENSE", "THIRD-PARTY-NOTICES")) {
        if (Test-Path -LiteralPath (Join-Path $root $file)) { Copy-Item (Join-Path $root $file) $stage }
    }
    foreach ($pair in @(
        @("licenses\herdr-core\LICENSE", "herdr-core-LICENSE.txt"),
        @("licenses\herdr-core\THIRD-PARTY-NOTICES", "herdr-core-THIRD-PARTY-NOTICES.txt")
    )) {
        if (Test-Path -LiteralPath (Join-Path $root $pair[0])) { Copy-Item (Join-Path $root $pair[0]) (Join-Path $stage $pair[1]) }
    }
    Copy-Item "$PSScriptRoot\installer\Uninstall-Sasori.ps1" $stage
    Set-Content -Path (Join-Path $stage "VERSION.txt") -Value "Sasori $version ($Target)" -Encoding UTF8

    $portable = Join-Path $dist "Sasori-$version-windows-$Target-portable.zip"
    if (Test-Path -LiteralPath $portable) { Remove-Item -LiteralPath $portable -Force }
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $portable -CompressionLevel Optimal

    $payloadZip = Join-Path $work "payload.zip"
    Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $payloadZip -CompressionLevel Optimal

    $buildInfo = Join-Path $build "BuildInfo.cs"
    $version4 = if ($version -match '^\d+\.\d+\.\d+$') { "$version.0" } elseif ($version -match '^\d+\.\d+$') { "$version.0.0" } else { "0.0.0.0" }
    @"
using System.Reflection;
[assembly: AssemblyTitle("Sasori Setup")]
[assembly: AssemblyDescription("Sasori installer")]
[assembly: AssemblyProduct("Sasori")]
[assembly: AssemblyCompany("Sasori")]
[assembly: AssemblyVersion("$version4")]
[assembly: AssemblyFileVersion("$version4")]
internal static class BuildInfo
{
    public const string Version = "$version";
    public const string Arch = "$Target";
}
"@ | Set-Content -Path $buildInfo -Encoding UTF8

    $framework = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319"
    if (-not (Test-Path -LiteralPath "$framework\csc.exe")) { $framework = "$env:WINDIR\Microsoft.NET\Framework\v4.0.30319" }
    $csc = Join-Path $framework "csc.exe"
    if (-not (Test-Path -LiteralPath $csc)) { throw "csc.exe not found in the .NET Framework directory." }
    $setup = Join-Path $dist "Sasori-$version-windows-$Target-setup.exe"
    if (Test-Path -LiteralPath $setup) { Remove-Item -LiteralPath $setup -Force }
    $icon = Join-Path $root "assets\icons\sasori.ico"
    $cscArgs = @(
        "/nologo",
        "/target:winexe",
        "/optimize+",
        "/out:$setup",
        "/win32icon:$icon",
        "/resource:$payloadZip,SasoriPayload.zip",
        "/r:$framework\System.dll",
        "/r:$framework\System.Core.dll",
        "/r:$framework\System.Windows.Forms.dll",
        "/r:$framework\System.IO.Compression.dll",
        "/r:$framework\System.IO.Compression.FileSystem.dll",
        "$PSScriptRoot\installer\SasoriSetup.cs",
        $buildInfo
    )
    & $csc @cscArgs
    if ($LASTEXITCODE -ne 0) { throw "Installer compilation failed (exit $LASTEXITCODE)." }

    foreach ($artifact in @($setup, $portable)) {
        $hash = Get-Sha256 $artifact
        $name = Split-Path -Leaf $artifact
        Set-Content -Path "$artifact.sha256" -Value "$hash  $name" -Encoding ASCII
        Write-Output ("{0}  {1}  ({2:N0} bytes)" -f $hash, $name, (Get-Item -LiteralPath $artifact).Length)
    }
} finally {
    if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue }
}
