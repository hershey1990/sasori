# Runs the integration suite against a private herdr-core. See crates/sasori-protocol/tests/compat.rs.
param([string]$Hc = '')

if ($Hc) { $env:SASORI_CORE = (Resolve-Path $Hc).Path }
$bin = if ($env:SASORI_CORE) { $env:SASORI_CORE } else { 'hc' }
Write-Host "herdr-core under test: $(& $bin --version)"
cargo test --locked -p sasori-protocol --test compat -- --ignored --nocapture
exit $LASTEXITCODE
