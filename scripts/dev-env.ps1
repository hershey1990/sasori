# Isolated core and home under .dev\<Name>, so development never touches the
# real herdr-core, its terminals or an installed Sasori. Dot-source it.
param([string]$Name = 'dev')

. "$PSScriptRoot\env-windows.ps1"

$root = Join-Path (Split-Path $PSScriptRoot -Parent) ".dev\$Name"
New-Item -ItemType Directory -Force "$root\home", "$root\state", "$root\config", "$root\tmp" | Out-Null

$env:SASORI_HOME = "$root\home"
$env:SASORI_TEST_TMPDIR = "$root\tmp"
$env:XDG_STATE_HOME = "$root\state"
$env:XDG_CONFIG_HOME = "$root\config"
# gh reads XDG_CONFIG_HOME too; keep pointing it at the real logged-in gh config
# so the dev home stays isolated without losing GitHub CLI authentication.
if (-not $env:GH_CONFIG_DIR -and $env:APPDATA) {
    $env:GH_CONFIG_DIR = Join-Path $env:APPDATA "GitHub CLI"
}
$env:HC_SESSION = "sasori-$Name"
$env:HC_SOCKET = $null
# Set inside terminals of another core; it would point hc back there.
$env:HC_TERMINAL_ID = $null
