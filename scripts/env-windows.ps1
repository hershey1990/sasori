# Toolchain environment for building on Windows. Dot-source it: . .\scripts\env-windows.ps1
# See docs/spike-compilacion.md for why each variable is needed.

$sdkArch = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }

# Zig 0.16.0 for aarch64 Windows crashes on start (0xC0000005). The x86_64 build
# runs emulated and cross-compiles to the same aarch64-windows-msvc library.
if (-not $env:ZIG) {
    $local = "$env:LOCALAPPDATA\sasori-tools\zig-x86_64-windows-0.16.0\zig.exe"
    if (Test-Path $local) {
        $env:ZIG = $local
    } else {
        $onPath = Get-Command zig -ErrorAction SilentlyContinue
        if ($onPath) { $env:ZIG = $onPath.Source }
    }
}
if (-not $env:ZIG) { throw 'Zig 0.16.0 not found. Set ZIG to zig.exe.' }

if (-not $env:LIBCLANG_PATH) { $env:LIBCLANG_PATH = "$env:ProgramFiles\LLVM\bin" }
if (-not (Test-Path "$env:LIBCLANG_PATH\libclang.dll")) { throw "libclang.dll not found in $env:LIBCLANG_PATH. Install LLVM or set LIBCLANG_PATH." }

# Build scripts look up rc.exe through a registry key that can point nowhere, so put it on PATH.
$sdkBin = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\$sdkArch\rc.exe" -ErrorAction SilentlyContinue |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
if (-not $sdkBin) { throw "rc.exe for $sdkArch not found. Install the Windows SDK." }

# clang on PATH: ring needs it to assemble its aarch64 Windows code.
$env:Path = "$env:LIBCLANG_PATH;$($sdkBin.DirectoryName);$env:Path"

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) { $env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path" }
