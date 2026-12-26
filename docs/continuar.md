# Cómo continuar

Relevo para el próximo agente o desarrollador. Leer antes: `AGENTS.md`, `.agents/skills/sasori-project/SKILL.md`, [plan-implementacion.md](plan-implementacion.md), [decisiones.md](decisiones.md), [upstream.md](upstream.md) y [spike-compilacion.md](spike-compilacion.md). El diseño está fuera del repo, en `../design/` (no modificarlo).

## Alcance acordado

Documentos + spike + **Corte 1**, y parar para revisión. Decisiones del usuario: conservar terminal/Ghostty/cliente y escribir la ventana desde cero; documento de workspace propio `sasori`.

## Estado del Corte 1

Completo. Pendiente antes de seguir: revisión del usuario del PR #1 y aprobación explícita para empezar el Corte 2 (workspace diario). No iniciar el Corte 2 sin esa aprobación.

Hecho:
- Build nativo Windows ARM64.
- Mods, QuickJS, telemetría, actualizador e instalador del core eliminados.
- `sasori-protocol` (tipos generados desde `hc schema`) y `sasori-domain`.
- Ventana: lista de terminales, adjuntar, crear, estados de conexión.
- `New terminal`, `Ctrl+Shift+T`, `Core stopped` con `Start core`, copiar, pegar y buscar comprobados en pantalla contra un core aislado.
- Corregido: tras `Start core`, el visor pierde el terminal y espera al evento `restarted`; `Shell` reintenta el attach cuando llega un `Upsert` del terminal adjunto.
- Recetas `just` probadas: `build`, `dev`, `test`, `compat` (sin argumento y con ruta), `schema-check`, `schema-update`, `deny`, `notices`, `install` y `hc`.
- Corregidos `compat` sin argumento y la captura de `hc schema` en PowerShell (UTF-8 sin corromper guiones largos).
- Pruebas de UI de `src/views/shell.rs`: estados de conexión, selección al aplicar `Reset`/`Upsert`/`Removed`, y reintento de attach tras `Upsert`.
- Instalador `scripts/install-windows.ps1` y receta `just install`: release, copia atómica con rollback a `%LOCALAPPDATA%\Programs\Sasori`, acceso directo `Sasori.lnk` en el menú Inicio, y copia de `LICENSE`/`THIRD-PARTY-NOTICES`.
- Licencias: `deny.toml` sin fuentes git de QuickJS/LLRT; `cargo deny check` en verde sin avisos; `THIRD-PARTY-NOTICES` y `licenses/` regenerados con solo las dependencias y componentes actuales (script `just notices` restaurado y adaptado a cargo-about 0.9.3/Bun; test `tests/notices.rs`).
- Matriz de compatibilidad: `hc` 0.1.12, 0.1.13, 0.1.15, 0.1.18, 0.1.23 y `herdr-core` `main` (`b7a5ad1`, compilado desde fuente) — 3/3 en `compat` en todos. `schema-gen --check` en verde contra 0.1.23 y contra el `hc` construido de `main`.
- Dos clientes en el mismo terminal comprobado con la app oficial v0.1.21 y core aislado (ver [decisiones.md](decisiones.md), sección G01): con `main`/`size_control` el PTY conserva el tamaño del primer visor y Sasori muestra `Another client is controlling this pane` + `Click to fit`; con 0.1.23 el nuevo `terminal.attach` reclama el tamaño del PTY (114×37 → 162×53).
- Suite: 237 pruebas en verde (`213` de la app, `2` de notices, `5` de dominio, `17` de protocolo), más `compat` 3/3 por core.
- Instalación real verificada: `Sasori.exe` en `%LOCALAPPDATA%\Programs\Sasori`, acceso directo en el menú Inicio y arranque del release con entorno aislado.

Pendiente:
- Nada del Corte 1.
- Corte 2 (workspace diario) espera aprobación del usuario.

## Entorno (máquina de Gershell)

```powershell
. .\scripts\env-windows.ps1     # Rust 1.95.0, Zig, libclang, rc.exe
. .\scripts\dev-env.ps1         # además, core y home aislados en .dev\
cargo test -p sasori -p sasori-domain -p sasori-protocol
powershell -ExecutionPolicy Bypass -File scripts\compat.ps1 -Hc <ruta a hc.exe>
```

- Zig 0.16.0 **x86_64** en `%LOCALAPPDATA%\sasori-tools\` (el ARM64 se cae). Ahí también hay `hc-0.1.11` a `hc-0.1.18` para compatibilidad.
- `scripts\window-shot.ps1 -ProcessId <pid> -Path x.png` captura solo la ventana de Sasori.
- `just notices` requiere `cargo-about 0.9.3` (con `--features cli`) y Bun instalados; ya quedaron en esta máquina.
- La app oficial v0.1.21 y el core aislado se pueden probar con `HERDR_APP_HOME`, `HERDR_CORE_DIRS`, `HERDR_APP_NO_UPDATE=1`, `HERDR_TELEMETRY=0`, `HC_SESSION` y `XDG_*` propios; nunca usar el home/sesión reales.
- Nunca usar el core real: los builds debug se niegan a arrancar sin entorno aislado. Los builds release instalados respetan las mismas variables de aislamiento.

## Git

- Git flow: `main`, `develop` (rama por defecto), `feature/*` con PR hacia `develop`.
- Remotes: `origin` = `git@github.com:hershey1990/sasori.git`; `upstream` = `herdrdev/herdr-app`.
- Autor: `Gershell Lopez <grlopez90@gmail.com>` (configurado en el repo). No usar emails de trabajo.
- La llave SSH por defecto de `github.com` es la de `hershey1990`. Para `gh`, la cuenta activa es otra: `$env:GH_TOKEN = gh auth token --user hershey1990`.
- El repo es **público**. Las skills de terceros están ignoradas (sin archivos de licencia); se reinstalan según `skills-lock.json`.
