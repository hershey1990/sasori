# Cómo continuar

Relevo para el próximo agente o desarrollador. Leer antes: `AGENTS.md`, `.agents/skills/sasori-project/SKILL.md`, [plan-implementacion.md](plan-implementacion.md), [decisiones.md](decisiones.md), [upstream.md](upstream.md) y [spike-compilacion.md](spike-compilacion.md). El diseño está fuera del repo, en `../design/` (no modificarlo).

## Alcance acordado

Documentos + spike + **Corte 1** + **Corte 2**, y seguir por cortes sin pedir confirmación por cada detalle. Decisiones del usuario: conservar terminal/Ghostty/cliente y escribir la ventana desde cero; documento de workspace propio `sasori`; ramas, commits y comentarios de código en inglés desde el Corte 2.

## Estado del Corte 3 (Files)

Completo en la rama `feature/corte-3-files`. El panel Files, la búsqueda en archivos y el visor/editor con guardado seguro cubren las pantallas 03 y 09 y los estados vacío/cargando/error de G06. Próximo: Corte 4 (Changes y commit con IA), pantallas 02, 04 y 10-13.

Hecho:
- `sasori-domain::workspace`: proyectos (folder/máquina), spaces, tabs, árbol de splits fila/columna con pesos, inserción antes/después del pane enfocado, foco, zoom, cierre con vecino, reconciliación con terminales vivos, subagentes por `parent`, anchos de sidebar/inspector y persistencia JSON versionada. 16 pruebas de dominio (incluye 2, 3 y 4 panes, split antes/después, resize, zoom, reconciliación y round-trip).
- `sasori-protocol`: `doc.get`/`doc.set`, `terminal.kill`, `machine.list`, eventos `DocChanged`, `parent` y `activity_ms` en `Terminal`; `USES` exige los métodos nuevos. 19 pruebas de protocolo.
- `views/shell.rs`: sidebar virtualizada de máquinas, proyectos/worktrees (rama y worktree detectados con `git rev-parse` en segundo plano), agentes y subagentes indentados; tabs con overflow y menú `More (N)`; splits redimensionables con divisores arrastrables y atajos; foco visible, zoom; paleta `Ctrl+P`; alta de proyecto con validación en segundo plano; cierre con confirmación; persistencia en `doc "sasori"` con conflicto y refresco al reconectar/activar ventana; panel Files/Search y visor/editor de archivo.
- Pruebas UI de `shell.rs`: 17 pruebas GPUI (estados de conexión, reconciliación de tabs/subagentes, cabecera de máquina remota, tick de estado sin reconstrucción, arrastre del divisor de splits, arrastre de los tiradores de sidebar e inspector, cierre con confirmación, paleta, alta de proyecto, reintento de attach, nombre vivo de sesión en tabs, selector de ramas, colapsar/expandir sidebar, árbol Files perezoso, botón flotante Files, búsqueda con resultados y apertura, y guardado/conflicto del editor) más las pruebas puras de overflow de tabs, actividad/títulos y mapeo de iconos; 7 pruebas de `files.rs` (árbol/`.gitignore`/orden, enlaces, búsqueda con filtros y flags, lectura BOM/CRLF/binario, guardado atómico y conflicto externo, git status, `safe_join`); 2 de `services` (git y favicon). Total app 238.
- Corte 2.5 (sidebar visual): búsqueda, `PROJECTS`, proyectos activos/inactivos con favicon o badge de inicial, tarjeta de space activo con icono de branch y título 12 px, rama/agentes/selección, worktrees inactivos, agentes de proyecto inactivo y footer `Settings`/`Help ?`; cabecera de 34 px con `Sasori` + selector de rama (lista ramas locales y cambia con `git switch` en segundo plano), búsqueda con botón de colapsar sidebar, tabs de 34 px rectangulares (sin esquinas redondeadas), icono de agente/terminal, título vivo, ` · blocked`/` · error`, activa `#292B30` y línea `#DA916E`; panes con borde `#303137`, cabecera `#191A1D` con icono/título/controles de 24 px; modales con scrim traslúcido; JetBrains Mono 14 px e interlineado 1.4 por defecto en UI y terminal; iconos SVG monocromos propios, logo OpenCode bitono propio, tiempos de actividad desde `status_ms`/`created_ms`. `ListState` variable; `git rev-parse --path-format=absolute` normaliza subcarpetas. Verificado en pantalla con core aislado, favicon local, 4 agentes y proyecto inactivo; pruebas GPUI de selector de ramas y colapso de sidebar. Decisiones en [decisiones.md](decisiones.md).
- Corte 3 (Files, pantallas 03 y 09, G06): árbol perezoso virtualizado con `.gitignore`, `.git/info/exclude`, entradas ignoradas visibles y atenuadas en color opaco, iconos propios por tecnología y marcadores Git; `notify` en hilo dedicado con debounce y refresco de carpetas expandidas; panel Search de 320 px con búsqueda en segundo plano, `Aa`, regex, filtros Include/Exclude, estados vacío/buscando/sin resultados/error y resultados agrupados que abren el archivo en la línea; visor/editor de 440 px con `EditorState` y números de línea, BOM/CRLF preservados, guardado atómico que rechaza sobrescritura externa, detección de cambios/borrados con `Reload`, confirmación al descartar y apertura en editor externo; barra inferior Files/Changes/Search y botón flotante `Files` al ocultar; `Ctrl+Alt+F` (búsqueda) y `Ctrl+S` (guardar). Verificado en pantalla con core aislado (árbol, búsqueda con filtros, visor); pruebas GPUI de árbol, botón Files, búsqueda y guardado/conflicto. Decisiones en [decisiones.md](decisiones.md).
- Verificado en pantalla con core aislado: `Ctrl+Shift+T`, `Ctrl+Shift+E` (2 y 3 panes), `Ctrl+Shift+D`, zoom, paleta con filtro y Enter, prompt de cierre, y persistencia tras reiniciar la app. El arrastre del divisor se cubre con una prueba GPUI de extremo a extremo (down/move/up sintéticos sobre el hitbox real).
- Compatibilidad: `just compat` pasa 4/4 en `hc` 0.1.12, 0.1.13, 0.1.15, 0.1.18, 0.1.23 y `herdr-core main` (compilado en `.dev/herdr-core`). `suite`: **275 pruebas en verde** (`238` app + `2` notices + `16` dominio + `19` protocolo), más 4 de compat ignoradas por defecto.
- Decisiones G02-G05, G06 y persistencia documentadas en [decisiones.md](decisiones.md).
- `README.md`, `docs/upstream.md`, `THIRD-PARTY-NOTICES` y este relevo actualizados.

Pendiente:
- Corte 4: Changes y commit con IA (pantallas 02, 04 y 10-13): estado de git por CLI en segundo plano, stage/unstage, diffs bajo demanda y cancelables, commit, commit & push, push y mensaje asistido con selector de proveedor. La IA nunca confirma el commit. Gaps G07 y G09. El botón Changes actual es visual y muestra el contador de cambios.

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
