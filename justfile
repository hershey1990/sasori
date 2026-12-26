set windows-shell := ["powershell.exe", "-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"]

default:
    @just --list

# Build the debug app.
build:
    . .\scripts\env-windows.ps1; cargo build --locked

# Run the app on its own core and home under .dev/, never the real ones.
dev *args:
    . .\scripts\dev-env.ps1; cargo run --locked -- {{args}}

# hc against the isolated development core, e.g. `just hc ls`.
hc *args:
    . .\scripts\dev-env.ps1; hc {{args}}

# Stop the isolated development core.
dev-stop:
    . .\scripts\dev-env.ps1; hc server stop

# Unit and UI tests, isolated.
test *args:
    . .\scripts\dev-env.ps1 -Name test; cargo test --locked -p sasori -p sasori-domain -p sasori-protocol {{args}}

# Integration tests against a private herdr-core. HC picks the binary.
compat hc="":
    . .\scripts\env-windows.ps1; powershell -NoProfile -ExecutionPolicy Bypass -File scripts\compat.ps1 -Hc "{{hc}}"

# Fail when the installed hc's schema differs from the integrated one.
schema-check:
    . .\scripts\env-windows.ps1; hc schema | Out-File -Encoding utf8 target\hc-schema.json; cargo run --locked -q -p schema-gen -- --check target\hc-schema.json

# Regenerate the schema snapshot and types from the installed hc.
schema-update:
    . .\scripts\env-windows.ps1; New-Item -ItemType Directory -Force target | Out-Null; hc schema | Out-File -Encoding utf8 target\hc-schema.json; cargo run --locked -q -p schema-gen -- target\hc-schema.json

# Licenses, advisories and sources.
deny:
    . .\scripts\env-windows.ps1; cargo deny check
