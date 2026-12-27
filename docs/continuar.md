# Cómo continuar

Relevo para el próximo agente o desarrollador. Leer antes: `AGENTS.md`, `.agents/skills/sasori-project/SKILL.md`, [plan-implementacion.md](plan-implementacion.md), [decisiones.md](decisiones.md), [upstream.md](upstream.md) y [spike-compilacion.md](spike-compilacion.md). El diseño está fuera del repo, en `../design/` (no modificarlo).

## Alcance acordado

Documentos + spike + **Corte 1** + **Corte 2**, y seguir por cortes sin pedir confirmación por cada detalle. Decisiones del usuario: conservar terminal/Ghostty/cliente y escribir la ventana desde cero; documento de workspace propio `sasori`; ramas, commits y comentarios de código en inglés desde el Corte 2.

## Estado del Corte 2 + Corte 2.5

Completo. El Corte 2.5 dejó la sidebar izquierda alineada con la pantalla 01 del diseño. Próximo: Corte 3 (Files), pantallas 03 y 09, más los estados vacío/loading/error de G06. No quedan pendientes del Corte 2/2.5.

Hecho:
- `sasori-domain::workspace`: proyectos (folder/máquina), spaces, tabs, árbol de splits fila/columna con pesos, foco, zoom, cierre con vecino, reconciliación con terminales vivos, subagentes por `parent`, persistencia JSON versionada. 15 pruebas de dominio (incluye 2, 3 y 4 panes, resize, zoom, reconciliación y round-trip).
- `sasori-protocol`: `doc.get`/`doc.set`, `terminal.kill`, `machine.list`, eventos `DocChanged`, `parent` y `activity_ms` en `Terminal`; `USES` exige los métodos nuevos. 19 pruebas de protocolo.
- `views/shell.rs`: sidebar virtualizada de máquinas, proyectos/worktrees (rama y worktree detectados con `git rev-parse` en segundo plano), agentes y subagentes indentados; tabs con overflow y menú `More (N)`; splits redimensionables con divisores arrastrables y atajos; foco visible, zoom; paleta `Ctrl+P`; alta de proyecto con validación en segundo plano; cierre con confirmación; persistencia en `doc "sasori"` con conflicto y refresco al reconectar/activar ventana; panel Files provisional hasta el Corte 3.
- Pruebas UI de `shell.rs`: 11 pruebas GPUI (estados de conexión, reconciliación de tabs/subagentes, cabecera de máquina remota, tick de estado sin reconstrucción, arrastre del divisor de splits, cierre con confirmación, paleta, alta de proyecto, reintento de attach, nombre vivo de sesión en tabs y selector de space/rama) más las pruebas puras de overflow de tabs, actividad/títulos y mapeo de iconos.
- Corte 2.5 (sidebar visual): búsqueda, `PROJECTS`, proyectos activos/inactivos, tarjeta de space activo con rama/agentes/selección, worktrees inactivos, agentes de proyecto inactivo y footer `Settings`/`Help ?` según las medidas exactas de `raw/figcraft-inspection.json` (tarjeta 212 px radio 10, cabecera 65 px, filas de 25 px con paso 26, tipografías 11/10/9 px y colores observados); barra de título propia de 34 px con `Sasori` + selector `space / rama` a la izquierda, tabs en el centro y controles Windows a la derecha; chevrones de trazo V; iconos SVG monocromos propios, logo OpenCode bitono propio, tiempos de actividad relativos desde `status_ms`/`created_ms`, título de tarjeta por worktree/rama y tabs con nombre vivo de sesión; tabs de 34 px con icono de agente/terminal, título de sesión, ` · blocked`/` · error`, activa `#292B30` con línea `#DA916E`; panes con borde `#303137` sin verde y cabecera `#191A1D` con icono, título y controles de 24 px. `ListState` variable para las tarjetas; `git rev-parse` normaliza rutas de subcarpetas. Verificado en pantalla con core aislado, repo `feat/pane-focus`, 4 agentes (Claude, Codex, OpenCode, oh-my-pi) y proyecto inactivo; medidas de borde/tarjeta comprobadas contra la captura y prueba GPUI del selector (abrir, listar spaces, elegir). Decisiones en [decisiones.md](decisiones.md), sección «Sidebar visual».
- Verificado en pantalla con core aislado: `Ctrl+Shift+T`, `Ctrl+Shift+E` (2 y 3 panes), `Ctrl+Shift+D`, zoom, paleta con filtro y Enter, prompt de cierre, y persistencia tras reiniciar la app. El arrastre del divisor se cubre con una prueba GPUI de extremo a extremo (down/move/up sintéticos sobre el hitbox real).
- Compatibilidad: `just compat` pasa 4/4 en `hc` 0.1.12, 0.1.13, 0.1.15, 0.1.18, 0.1.23 y `herdr-core main` (compilado en `.dev/herdr-core`). `suite`: **260 pruebas en verde** (`224` app + `2` notices + `15` dominio + `19` protocolo), más 4 de compat ignoradas por defecto.
- Decisiones G02–G05 y persistencia documentadas en [decisiones.md](decisiones.md).
- `README.md`, `docs/upstream.md` y este relevo actualizados.

Pendiente:
- Corte 3: Files (pantalla 03 y 09): árbol lazy virtualizado en memoria, `ignore` + `notify` con debounce, búsqueda con estados empty/loading/error, symlinks/junctions, visor, edición con guardado atómico que rechaza sobrescritura externa, apertura en editor externo. El panel derecho actual es un placeholder con carpeta/rama y toggle.

## Corte 1 (histórico)

Completo y fusionado en `develop` (PR #1, merge `0225081`). `New terminal`, `Ctrl+Shift+T`, `Core stopped` + `Start core`, copiar/pegar/buscar, instalador Windows con menú Inicio, licencias regeneradas, suite `compat` y prueba con app oficial + `herdr-core main` (`size_control` conserva el PTY del primer visor; 0.1.23 sin `size_control` lo cambia al último attach). Ver commits del PR #1 y secciones G01/G02–G05 en [decisiones.md](decisiones.md).

## Entorno (máquina de Gershell)

```powershell
. .\scripts\env-windows.ps1     # Rust 1.95.0, Zig, libclang, rc.exe
. .\scripts\dev-env.ps1         # además, core y home aislados en .dev\
cargo test -p sasori -p sasori-domain -p sasori-protocol
powershell -ExecutionPolicy Bypass -File scripts\compat.ps1 -Hc <ruta a hc.exe>
```

- Zig 0.16.0 **x86_64** en `%LOCALAPPDATA%\sasori-tools\` (el ARM64 se cae). Ahí también hay `hc-0.1.11` a `hc-0.1.18` para compatibilidad.
- `scripts\window-shot.ps1 -ProcessId <pid> -Path x.png` captura solo la ventana de Sasori.
- `just notices` requiere `cargo-about 0.9.3` (con `--features cli`) y Bun instalados; ya quedaron en esta máquina. Recordar correr `just notices` si cambia `Cargo.lock` o el inventario.
- `just install` compila release e instala en `%LOCALAPPDATA%\Programs\Sasori` con `Sasori.lnk` en el menú Inicio.
- La app oficial v0.1.21 y el core aislado se pueden probar con `HERDR_APP_HOME`, `HERDR_CORE_DIRS`, `HERDR_APP_NO_UPDATE=1`, `HERDR_TELEMETRY=0`, `HC_SESSION` y `XDG_*` propios; nunca usar el home/sesión reales.
- Nunca usar el core real: los builds debug se niegan a arrancar sin entorno aislado. Los builds release instalados respetan las mismas variables de aislamiento.

## Git

- Git flow: `main`, `develop` (rama por defecto), `feature/*` con PR hacia `develop`.
- Remotes: `origin` = `git@github.com:hershey1990/sasori.git`; `upstream` = `herdrdev/herdr-app`.
- Autor: `Gershell Lopez <grlopez90@gmail.com>` (configurado en el repo). No usar emails de trabajo. Ramas, commits y comentarios de código en inglés.
- La llave SSH por defecto de `github.com` es la de `hershey1990`. Para `gh`, la cuenta activa es otra: `$env:GH_TOKEN = gh auth token --user hershey1990`; con `gh` indicar siempre `-R hershey1990/sasori` (el remote `upstream` confunde el repo por defecto).
- El repo es **público**. Las skills de terceros están ignoradas (sin archivos de licencia); se reinstalan según `skills-lock.json`.
