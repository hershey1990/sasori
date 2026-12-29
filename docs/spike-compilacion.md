# Spike de compilación en Windows 11 ARM64

Base: `herdr-app` `v0.1.21` sin modificar (commit `4e6c8b3`), Ghostty `291fd05`.

## Resultado

- **Compila nativo en ARM64.** `herdr-app.exe` es PE `0xAA64`.
- **Renderiza.** La app abre contra un core aislado y dibuja su ventana.
- **Tests de `herdr-app`:** 652 pasan, 2 ignorados (requieren un core real aislado). `api_lock`, `commands`, `notices` y `skill` pasan.
- **Fallos, todos en el runtime de mods que Sasori elimina:** `kitchen_sink` termina con `STATUS_ACCESS_VIOLATION` (JIT de QuickJS) y varios tests de `herdr-shell` (dependencias git de mods, JIT) fallan.

herdr-core no publica binarios ARM64 para Windows: `hc` es x64 y corre emulado. El instalador de Sasori (Corte 5.5) empaqueta un `herdr-core.exe` ARM64 nativo compilado desde `.dev/herdr-core` y lo coloca junto a `Sasori.exe`; también puede empaquetarse el `hc.exe` x64 para el instalador x64.

## Toolchain

| Herramienta | Versión | Notas |
|---|---|---|
| Visual Studio Build Tools | 2022 17.14, C++ ARM64 | |
| Windows SDK | 10.0.26100.0 | |
| Rust | 1.95.0 | Fijado en `rust-toolchain.toml`, igual que el CI de upstream |
| Zig | 0.16.0 **x86_64** | Ver abajo |
| LLVM | 21.1.8 ARM64 | `libclang` para bindgen y `clang` para `ring` |
| cargo-deny | 0.22.3 | |

`scripts/env-windows.ps1` prepara las variables. Uso:

```powershell
. .\scripts\env-windows.ps1
cargo build --locked
```

## Problemas y soluciones

**`rc.exe` no se encuentra** (falla `gpui-pre`). La clave nativa `KitsRoot10` del registro apunta a `C:\Program Files\Windows Kits\10\`, que no existe, y el fallback de `embed-resource` no soporta ARM64. El script añade el `bin\arm64` del SDK más reciente al PATH.

**Zig 0.16.0 ARM64 se cae** (`0xC0000005`) en cualquier comando de compilación, incluso con un proyecto vacío. Se usa el Zig x86_64, que corre emulado y compila cruzado a `aarch64-windows-msvc`; la librería sigue siendo nativa. Instalarlo desde <https://ziglang.org/download/> (verificando el SHA-256) en `%LOCALAPPDATA%\sasori-tools\`.

Si antes se ejecutó el Zig ARM64, borrar `%LOCALAPPDATA%\zig`: su caché global queda en un estado que cuelga `zig build`.

**`ring` necesita `clang`** en ARM64; por eso LLVM va en el PATH.
