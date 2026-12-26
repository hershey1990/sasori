# Cómo continuar

Relevo para el próximo agente o desarrollador. Leer antes: `AGENTS.md`, `.agents/skills/sasori-project/SKILL.md`, [plan-implementacion.md](plan-implementacion.md), [decisiones.md](decisiones.md), [upstream.md](upstream.md) y [spike-compilacion.md](spike-compilacion.md). El diseño está fuera del repo, en `../design/` (no modificarlo).

## Alcance acordado

Documentos + spike + **Corte 1**, y parar para revisión. Decisiones del usuario: conservar terminal/Ghostty/cliente y escribir la ventana desde cero; documento de workspace propio `sasori`.

## Estado del Corte 1

Hecho:
- Build nativo Windows ARM64.
- Mods, QuickJS, telemetría, actualizador e instalador del core eliminados.
- `sasori-protocol` (tipos generados desde `hc schema`) y `sasori-domain`.
- Ventana: lista de terminales, adjuntar, crear, estados de conexión.
- 231 pruebas en verde; `compat` 3/3 en hc 0.1.12 y 0.1.23.
- Comprobado a mano: la app abre, lista y adjunta un terminal en un core aislado.

Pendiente, en este orden:
1. Verificar en la app: botón `New terminal` / `Ctrl+Shift+T`, estado `Core stopped` con `Start core`, copiar/pegar/buscar. No se han probado en pantalla.
2. Probar las recetas `just` (`build`, `dev`, `test`, `compat`, `schema-check`, `schema-update`, `deny`). Se ejecutaron los comandos que envuelven, **no las recetas**; `schema-check` nunca se ejecutó.
3. Pruebas de UI de `src/views/shell.rs` (aplicar `SessionEvent` y comprobar estado y selección).
4. Instalador `scripts/install-windows.ps1` (`%LOCALAPPDATA%\Programs\Sasori`, menú Inicio) y receta `just install`.
5. Licencias: `deny.toml` aún lista fuentes git de QuickJS; `cargo deny check`; regenerar `THIRD-PARTY-NOTICES` y `licenses/` (todavía son los de upstream e incluyen dependencias eliminadas).
6. Matriz contra herdr-core `main` (compilar desde fuente).
7. Comprobar qué pasa al adjuntar un terminal abierto también en la app oficial (tamaño del PTY).

Después: Corte 2 (workspace diario).

## Entorno (máquina de Gershell)

```powershell
. .\scripts\env-windows.ps1     # Rust 1.95.0, Zig, libclang, rc.exe
. .\scripts\dev-env.ps1         # además, core y home aislados en .dev\
cargo test -p sasori -p sasori-domain -p sasori-protocol
powershell -ExecutionPolicy Bypass -File scripts\compat.ps1 -Hc <ruta a hc.exe>
```

- Zig 0.16.0 **x86_64** en `%LOCALAPPDATA%\sasori-tools\` (el ARM64 se cae). Ahí también hay `hc-0.1.11` y `hc-0.1.12` para compatibilidad.
- `scripts\window-shot.ps1 -ProcessId <pid> -Path x.png` captura solo la ventana de Sasori.
- Nunca usar el core real: los builds debug se niegan a arrancar sin entorno aislado.

## Git

- Git flow: `main`, `develop` (rama por defecto), `feature/*` con PR hacia `develop`.
- Remotes: `origin` = `git@github.com:hershey1990/sasori.git`; `upstream` = `herdrdev/herdr-app`.
- Autor: `Gershell Lopez <grlopez90@gmail.com>` (configurado en el repo). No usar emails de trabajo.
- La llave SSH por defecto de `github.com` es la de `hershey1990`. Para `gh`, la cuenta activa es otra: `$env:GH_TOKEN = gh auth token --user hershey1990`.
- El repo es **público**. Las skills de terceros están ignoradas (sin archivos de licencia); se reinstalan según `skills-lock.json`.
