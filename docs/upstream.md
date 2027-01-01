# Cambios respecto a upstream

Base: `herdrdev/herdr-app` `v0.1.21` (`4e6c8b3`), Ghostty `291fd05`. Upstream está configurado como remote `upstream`.

## Eliminado

Mods y QuickJS (`crates/herdr-shell`, `vendor/quickjs-jit-runtime`, `defaults/`, `api/`), la ventana basada en mods, telemetría, autoactualizador, instalador/actualizador del core, sonidos, distribución y sus scripts.

## Movido

| Upstream | Sasori |
|---|---|
| `src/hc.rs` | `crates/sasori-protocol/src/client.rs` |
| `distribution/core-version` | `crates/sasori-protocol/core-version` |

## Modificado

Revisar al sincronizar con upstream:

| Archivo | Cambio |
|---|---|
| `crates/sasori-protocol/src/client.rs` | El comando de conexión es un parámetro; timeout de hello para todo core; los eventos informan qué terminal cambió; métodos requeridos reducidos; guardia contra llamadas en el hilo de UI |
| `src/terminal.rs` | Acción propia, avisos como evento, lista de terminales vivos para enlaces |
| `src/terminal/drag_paths.rs` | `DraggedPaths` propio |
| `src/links.rs` | Sin dependencia de los layouts |
| `src/core_bin.rs` | Descubrimiento y estado del core; prioriza `SASORI_CORE`, luego el `herdr-core.exe` empaquetado junto a `Sasori.exe` |
| `src/bench.rs` | Sin métricas de mods |
| `build.rs`, `Cargo.toml` | Identidad `sasori` |
| `scripts/install-windows.ps1` | Instalador local en `%LOCALAPPDATA%\Programs\Sasori`, accesos directos, icono, refresco de caché de Explorer; copia `sasori-agent-hook.exe` y `herdr-core.exe` si está compilado |
| `scripts/package-windows.ps1`, `scripts/installer/*` | Empaquetado de releases Windows ARM64/x64: ZIP portable e instalador C# autocontenido con payload, accesos directos, registro de desinstalación y desinstalador |
| `licenses/herdr-core/*` | Licencia Apache-2.0 y avisos de terceros del `herdr-core` empaquetado por el instalador |
| `scripts/notices.ts`, `scripts/notices.hbs`, `tests/notices.rs`, `licenses/inventory.json` | Generación adaptada a Sasori, salida de cargo-about por archivo en Windows e inventario sin mods ni QuickJS |
| `justfile` | Recetas aisladas, `install`, `package`, `notices` y captura de esquema sin corromper UTF-8 |
| `crates/sasori-domain/src/workspace.rs` | Modelo propio de proyectos, spaces, tabs, splits, foco y reconciliación con el documento `sasori` |
| `crates/sasori-protocol/src/client.rs`, `session.rs`, `mapping.rs` | `doc.get`/`doc.set`, `terminal.kill`, eventos de documento y `parent` para subagentes |
| `src/views/shell.rs` | Shell del workspace: sidebar, tabs, panes, Files/Search, Changes y diff, dock de editor, paleta, diálogos y persistencia |
| `src/syntax.rs` | Adaptador de syntect y paleta para el resaltado del editor nativo |
| `src/files.rs` | Árbol, búsqueda, guardado atómico y watcher de archivos |
| `src/folder_picker.rs` | Selector de carpetas nativo del sistema para agregar proyectos |
| `src/editors.rs` | Detección de editores instalados (VS Code, Zed, Cursor, Windsurf) y apertura del proyecto en el elegido |
| `src/git.rs` | Git por CLI en segundo plano: estado staged/unstaged, stage, commit, push, historial, diffs y borrador de mensaje |
| `src/worktrees.rs` | Creación/eliminación de worktrees desde rama, issue, PR o nombre con git/gh en segundo plano |
| `src/notes.rs` | Notas de proyecto en `<SASORI_HOME>/notes.json` con guardado atómico |
| `src/github.rs` | Listado de issues y PRs con `gh` CLI en segundo plano, resumen de links para hover cards, fallback entre cuentas de `gh` y detección de remotos GitHub |
| `src/insights.rs` | Puertos locales en escucha y parsing para el panel de recursos |
| `src/agents.rs` | Detección de CLIs de agentes instalados (Claude, Codex, OpenCode, Copilot, Pi, Antigravity) y argv para iniciar sesiones |
| `src/notifications.rs`, `src/agent_integrations.rs`, `src/bin/sasori-agent-hook.rs` | Reglas de alertas nativas OS, tags de toast, instalación de hooks/plugins/extensiones/statusLine para Claude/Codex/OpenCode/Copilot/Pi/Antigravity y emisor OSC 7501 |
| `src/settings.rs` | Preferencias persistidas en `<SASORI_HOME>/settings.json` y aplicadas al terminal; toggles de notificaciones |
| `src/keys.rs` | Atajos globales del workspace y del editor |
| `src/services.rs` | Consulta de rama/worktree de git en segundo plano |

## Sin cambios

`crates/ghostty-sys`, `vendor/gpui-*`, `vendor/zed-xim`, `vendor/xim-ctext`, `src/vt.rs`, `src/sprites.rs`, `src/win32_keys.rs`, `src/spawn.rs`, `src/wsl.rs`.
