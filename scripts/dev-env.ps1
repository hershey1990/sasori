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
$env:HC_SESSION = "sasori-$Name"
$env:HC_SOCKET = $null
# Set inside terminals of another core; it would point hc back there.
$env:HC_TERMINAL_ID = $null
