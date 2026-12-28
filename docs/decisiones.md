# Decisiones provisionales

Decisiones de ingeniería para los huecos del diseño (`design/GAPS.md`). No modifican el diseño aprobado; se revisan cuando el diseño cubra cada caso.

## Conexión con herdr-core (G01)

| Estado | Qué se muestra | Acción |
|---|---|---|
| Conectando | Aviso sobre el área principal | Ninguna |
| Conectado | `Local · herdr-core <versión>` en la barra de estado | Todas |
| Reconectando | Motivo, intento y segundos (espera 1, 2, 4, 8, 10 s) | `Retry now` |
| Core detenido | `herdr-core is stopped.` | `Start core` |
| Sin core | Indica instalarlo desde herdr.dev | `Retry now` |
| Actualización requerida | Versión detectada y necesaria | `Retry now`; Sasori no actualiza el core |

- Al abrir Sasori, `hc connect` arranca el core si está detenido. Después, un core detenido no se vuelve a arrancar sin una acción explícita.
- Sin conexión no se crea ni se adjunta nada.

## Dos clientes en el mismo terminal (G01)

Sasori y la app oficial pueden adjuntarse al mismo terminal del core.

- Con herdr-core `main`, que negocia `size_control`, el primer visor conserva el mando del tamaño del PTY. Sasori se une en modo pasivo, dibuja la rejilla del visor activo y muestra `Another client is controlling this pane` con `Click to fit`; solo cambia el PTY cuando la persona pulsa `Click to fit`. Comprobado con la app oficial v0.1.21 y `herdr-core` `main` compilado: el PTY sigue en 114×37 al abrir Sasori, cuyo panel mide 162×53.
- Con herdr-core `0.1.23`, que no tiene `size_control`, cada `terminal.attach` reclama el tamaño. Al abrir Sasori sobre un terminal que ya está abierto en la app oficial, el PTY pasa al tamaño del panel de Sasori (114×37 → 162×53) y la app oficial conserva su rejilla anterior. Es comportamiento de ese core; Sasori no envía un tamaño extra al adjuntarse.

## Versión mínima del core

`0.1.12` (upstream admite `0.1.11`). En 0.1.11, `hc server status` arranca un core detenido, y Sasori lo usa para saber si está corriendo sin arrancarlo. Verificado con la suite `just compat` en 0.1.12, 0.1.13, 0.1.15, 0.1.18, 0.1.23 y `herdr-core` `main` compilado desde fuente.

## Ventana y layout (G02, G05)

- Ventana mínima 720 × 480 con barra de título propia de 34 px (`appears_transparent`): en la izquierda va la cabecera de la sidebar con `Sasori` y el selector `space / rama` (JetBrains Mono 14 px; el texto muestra el space activo y su rama; al pulsar se abre el selector de ramas); en el centro los tabs rectangulares sin esquinas redondeadas; a la derecha un área de arrastre y los controles Windows de 46 × 34 (`minimizar`, `maximizar`, `cerrar`) con áreas nativas `WindowControlArea`. La barra nativa de Windows se oculta para no duplicar `Sasori` y mantener la fila de 34 px; el título nativo sigue asignado para la barra de tareas. En Corte 1 solo había un pane; el Corte 2 añade tabs y splits.
- Sidebar izquierda redimensionable con 228 px por defecto (180–420 px) y panel derecho redimensionable con 240 px para Files, 320 px para Search (pantalla 09) y 440 px para el visor/editor (G06 no dibuja archivo abierto); ambos se arrastran desde un tirador de 7 px sobre su borde (con resaltado `#4A4D52` al pasar el ratón o arrastrar) y se guardan en el documento del workspace. El inspector conserva al menos 320 px para el área central y limita su ancho a 200–720 px. El panel Files se oculta automáticamente por debajo de 1000 px de ancho de ventana sin perder la preferencia guardada; `Ctrl+Shift+B` lo muestra u oculta y, si se oculta con la preferencia activa, queda un botón flotante `Files` arriba a la derecha (pantalla 08).
- Tabs de 34 px de alto, entre 118 y 226 px de ancho, rectangulares (sin bordes redondeados), el icono del agente o de terminal más el título vivo de la sesión; si el estado es bloqueado/error añaden ` · blocked` / ` · error`. La tab activa usa fondo `#292B30`, texto JetBrains Mono 14 px Semi Bold `#F0E7E1` y línea inferior de 2 px `#DA916E` (sin acento verde); las inactivas usan `#1C1D21`, texto `#B8BCC3`/`#C5C9CE`, sin borde verde. Si no caben, las primeras posiciones quedan visibles, la activa siempre se muestra y el botón `More (N)` abre un menú con todas las tabs.
- El área central es un árbol de panes fila/columna: admite 1, 2, 3 y 4 panes (o más) anidando splits. Dividir en el mismo eje inserta un hermano; el tamaño inicial se reparte a la mitad del pane objetivo. Los divisores tienen una línea de 3 px con un área de arrastre de 7 px que se resalta al pasar el ratón; los pesos se persisten y `Ctrl+Alt+←/→` ajusta el pane enfocado un 5 %. El redimensionado de la ventana reflowa los panes con `flex_grow`. Cada pane tiene fondo `#0E0F11` y borde de 1 px `#303137` (sin borde verde); su cabecera de 34 px es `#191A1D` con el icono del agente/terminal, el título de la sesión (`etiqueta · programa`, p. ej. `OpenCode · PowerShell`), y los controles de 24 px dividir, más acciones y cerrar.
- Foco visible: el pane enfocado tiene cabecera con título iluminado (`#F0E7E1`, o `#E7B398` en Claude) y el terminal recibe el foco; al pulsar un pane, cambiar de tab o cerrar un pane el foco pasa al pane vecino. Zoom muestra solo el pane enfocado y sigue el foco mientras está activo.
- Cerrar un pane con terminal pide confirmación indicando qué terminal(es) se terminarán en `herdr-core`; cerrar la última pane cierra la tab y deja la space sin tabs. Cerrar una tab enumera todos sus terminales antes de confirmar.
- Archivos (Corte 3, G06): ver [Archivos y búsqueda](#archivos-y-búsqueda-corte-3-g06).

## Sidebar, proyectos y agentes (G03)

- La sidebar se dibuja con una lista uniforme virtualizada y filas de descriptores cacheadas. Se reconstruye solo cuando cambia la estructura del workspace, los proyectos o la lista de terminales; un tick de estado/atención actualiza la fila visible sin reconstruir el documento ni las filas.
- Máquinas: `Local` siempre está presente; las máquinas remotas salen de `machine.list` cuando el core las conoce. Cada máquina agrupa sus proyectos.
- Proyectos/folders: se añaden explícitamente con el botón `+` o la paleta mediante un campo de ruta; se guardan en el documento `sasori` con nombre, carpeta y máquina. Un high-level project es también el folder de arranque de sus terminales. En segundo plano se consulta `git rev-parse` para mostrar rama y si es un worktree enlazado; nunca se ejecuta git en el hilo de UI.
- Agentes y subagentes: los terminales raíz se agrupan en su proyecto por ruta más larga (o por `parent` si son hijos) y se les asigna una tab automáticamente al reconciliar. Los hijos con `parent` se muestran indentados bajo su agente padre en la sidebar y no abren tab propia hasta que la persona los selecciona. El estado y palabras de atención usan los reportes OSC 7501 del core; no se usan logos de agentes (G11), solo punto de estado y palabra.
- Un proyecto se puede colapsar; el estado se persiste. Los proyectos sin terminales siguen visibles para poder lanzar uno nuevo en su carpeta.

## Sidebar visual (Corte 2.5; G02, G03, G04, G13, G14)

- La sidebar izquierda sigue las medidas de la pantalla 01 exportada en `raw/figcraft-inspection.json`, con JetBrains Mono 14 px e interlineado 1.4 por defecto: cabecera de 34 px con `Sasori` + selector de rama (`space / rama`, truncado; al pulsar lista las ramas locales del proyecto activo y la actual marcada), búsqueda de 208 x 30 (radio 5) con icono de colapsar sidebar al lado, cabecera `PROJECTS` de 20 px con sus acciones, lista y pie de 67 px con `Settings` / `Help ?`. Colapsar oculta la sidebar y deja el botón de expandir al inicio de la barra de tabs (estado de sesión, no persistido).
- La lista usa `ListState` con medición variable. La tarjeta activa mide 212 px, tiene radio 10 y borde `#393B40`; la cabecera ocupa 65 px (título 11 px Semi Bold `#F1F2F4`, badge `primary` de 48 x 16 con fondo `#34363A`, rama y `N agents` de 10 px) y cada fila de agente mide 25 px con paso 26, radio 4 y selección `#383A3F`, con el icono en un slot de 17 px. Los colores nuevos (`#2A2C30`, `#969CA5`, `#A2A6AD`, etc.) son observados en la captura 01 y quedan provisionales como los demás (G13).
- Los iconos de UI son máscaras SVG monocromas propias en `assets/icons/sidebar/` teñidas con el color semántico. El logo de OpenCode se recreó como raster bitono propio (`opencode.png`, 11 x 14, `#E0E5EA` / `#9FA6AC` con el recorte superior) para conservar la forma y el contraste del handoff sin copiar el PNG original (G11). La detección usa `name`, `program`, título y `app` del estado: Claude (estrella naranja), OpenCode (logo bitono), Oh My Pi/`pi`/`omp` (π), Codex (rombo `#D5E4DD`), revisión (documento), otro agente con estado (robot) y terminal (prompt). Los agentes reconocidos de proyectos inactivos también muestran su icono; los terminales genéricos mantienen la fila compacta del diseño.
- Datos y nombres: las filas de proyecto usan un favicon local si existe (`favicon.ico`/`.png`/`.svg` en raíz, `public/`, `static/`, `app/`, `src/app/` o `assets/`, leído en segundo plano) o, en su defecto, un badge cuadrado de 18 px con la inicial del proyecto y color derivado del nombre; las tarjetas y worktrees de rama usan un icono de branch pequeño (`branch.svg`, 14 px) en vez de favicon/letra, y las bolitas de estado quedan solo para agentes. El título de la tarjeta de rama usa 12 px Semi Bold (como el tamaño de `N agents`) y el título de proyecto conserva la jerarquía de la sidebar. La tarjeta y los worktrees toman el nombre de worktree/rama de sesión (cola de la rama: `feat/pane-focus` → `pane-focus`, `develop` → `develop`, `main` → `main`; carpeta si es worktree enlazado) para no repetir el nombre del proyecto; si la línea de rama coincide con el título se omite esa línea y la tarjeta se acorta 20 px; los tabs leen el nombre vivo del terminal (`name` o título) en cada render. La actividad relativa (`now`, `2m`, `1h`, `3d`) sale de `status_ms`/`created_ms` del core y, si hay atención, se muestra la palabra (`needs input` `#E5B980`, error `#FF9B9B`) en lugar del tiempo.
- Decisiones para huecos: el selector de la cabecera es de ramas (G08): lista ramas locales del proyecto activo y, al elegir otra, ejecuta `git switch` en segundo plano sin forzar/resetear; un fallo o conflicto se muestra como aviso y refresca la rama. `primary` es una etiqueta visual de la space activa; el chevron de `N agents` es decorativo hasta que el diseño defina colapsar agentes; `Settings`, `Help ?` y la acción de lista de `PROJECTS` son visuales hasta que existan sus flujos (G10). `+` abre el alta de proyecto, la búsqueda abre la paleta y existe `Ctrl+Shift+P` como alias además de `Ctrl+P` (la etiqueta muestra `Ctrl ⇧ P` como el diseño). El selector de rama cierra con Escape, al elegir una opción o al abrir paleta/prompt/búsqueda. Los chevrones usan el trazo en V de `chevron.svg` (`M0 0L3 3L6 0`, 1.3 px), no triángulos rellenos. Los worktrees inactivos se mapean a spaces del proyecto y sus agentes se ven al seleccionarlos; un proyecto inactivo muestra sus agentes directamente como en `sasori-docs`. El footer conserva 67 px y el borde superior de la captura.
- `git rev-parse` usa `--path-format=absolute` para comparar `--git-dir` y `--git-common-dir` en subcarpetas (antes una ruta relativa podía marcar un proyecto normal como worktree).

## Archivos y búsqueda (Corte 3; G06, G13, G14)

- **Árbol Files**: cabecera con icono de carpeta, nombre del proyecto/space y `×`; lista virtualizada (`ListState`) de filas de 22 px. Cada carpeta se lista en segundo plano solo al expandirse; los hijos se conservan en memoria al plegar. Respeta `.gitignore` (raíz y subcarpetas) y `.git/info/exclude`: oculta `.git`, muestra las entradas ignoradas atenuadas en color opaco `#6E737B` (icono y chevron al 55 % de opacidad) para distinguirlas sin esconderlas, y muestra archivos ocultos habituales (`.github`, `.gitignore`) como el diseño. Carpetas primero y orden alfabético sin distinguir mayúsculas. Los symlinks/junctions de carpeta se muestran marcados con `↗` y no se expanden para evitar ciclos; los archivos enlazados se abren normal.
- **Iconos y estado Git**: iconos propios por tecnología/color observado (Rust, TOML, Markdown, JSON/YAML, JS/TS, CSS, HTML/XML, Python, shell, imagen, genérico; `.gitignore` diamante, `Cargo.lock` engranaje) y carpeta `#88A2B0`. `git status --porcelain=v1 -z` se lee en segundo plano para marcar `A`, `M`, `D`, `R`, `U` (no seguidos) a la derecha y contar cambios en la navegación inferior. Sin git, no hay marcadores ni contador.
- **Actualización**: `notify` vigila de forma no recursiva la raíz, las carpetas expandidas y la carpeta del archivo abierto; su hilo dedicado registra/retira watches y el shell agrupa eventos con debounce de 180 ms antes de releer en segundo plano. Guardar un archivo refresca además el árbol y el estado Git de inmediato. Archivos nuevos/borrados aparecen sin reiniciar.
- **Estados y navegación**: carga (`Loading files…`), carpeta vacía (`No files in this folder.`), error con `Retry`, carpeta vacía anidada (`Empty folder`) y error de subcarpeta con reintento. La barra inferior de 34 px (`#151619`) tiene **Files** (36×28), **Changes** con contador (42×28) y **Search** (34×28), alineados a la derecha y con fondo `#30343A` en el activo. Changes es visual en el Corte 3: al pulsarlo muestra el aviso `Changes and diffs arrive with Corte 4.`; su flujo pertenece al Corte 4.
- **Search in files**: `Ctrl+Alt+F` o el botón Search abre el panel de 320 px y enfoca la consulta. Campo de 32 px con borde `#7186A2`, fondo `#23262D`, toggles `Aa` (sensible a mayúsculas) y `.*` (regex); ambos se activan visualmente. Fila `Include: <ruta|.>` desplegable con filtros Include (carpeta relativa o glob) y Exclude (globs/rutas separadas por coma o salto de línea). Búsqueda en segundo plano con `ignore` (respeta `.gitignore`, oculta archivos ocultos, no sigue symlinks, ignora binarios por NUL y archivos > 2 MB), debounce de 200 ms, cancelación por generación y tope de 1000 coincidencias (`truncated`). Resultados agrupados por archivo plegable, con icono, nombre, ruta, número de línea y fragmento recortado a 240 caracteres; clic en un resultado abre el archivo y salta a la línea. La consulta, filtros, toggles, plegado y resultados se conservan al alternar Files/Search; cambiar de proyecto/space reinicia árbol y búsqueda.
- **Estados de búsqueda**: vacío (`Search inside the workspace`), buscando (`Searching…`), sin resultados (`No results for “…”`), error de regex/filtro/ruta con `Retry`. Un Include que no sea carpeta relativa existente o glob dentro del workspace es error de filtro, no se sale de la raíz.
- **Visor/editor**: el diseño no dibuja archivo abierto; se resuelve dentro del inspector con 440 px: cabecera con volver, icono, nombre, punto de cambios sin guardar, `Save`, abrir en editor externo y `×`; cuerpo con `EditorState` (números de línea, fuentes monoespaciadas, sin wrap para código, undo/redo estándar) y pie con ruta, `LF`/`CRLF` y estado `Modified`/`Saved`. Límite de apertura 2 MB; binarios y no-UTF-8 muestran error con `Retry`; BOM UTF-8 y CRLF se preservan al guardar. `Ctrl+S` o la paleta guardan; `Save` se habilita con cambios.
- **Guardado seguro**: escribe un temporal único en la misma carpeta, hace `sync_all`, copia permisos y renombra atómicamente. Antes de escribir compara los bytes actuales en disco con los cargados/guardados por última vez; si difieren rechaza la escritura (`File changed on disk since it was opened. Reload before saving.`) y si el archivo desapareció devuelve `File was deleted on disk.`, sin sobrescribir nunca. El watcher también detecta cambios/borrados externos y muestra un banner con `Reload`; un guardado correcto limpia el aviso. Cambiar de archivo o cerrar con cambios pide confirmación (`Discard unsaved changes?`), y cancelar devuelve el foco al editor.
- **Editor externo**: el botón de la cabecera entrega el archivo al manejador del sistema (`ShellExecuteW` en Windows, vía `links::open`) en un hilo aparte; no bloquea la UI.

## Interacción, atajos y paleta (G04)

- Botones con hover y estado deshabilitado; las acciones que cambian el estado del core comprueban la conexión (`can_act`). Los campos de la paleta y del alta de proyecto tienen foco visible con borde de acento.
- Atajos globales: `Ctrl+Shift+T` nuevo terminal/tab, `Ctrl+P` / `Ctrl+Shift+P` paleta de comandos, `Ctrl+Shift+E` split terminal a la derecha en el tab activo, `Ctrl+Shift+D` split terminal abajo en el tab activo, `Ctrl+Shift+Z` zoom, `Ctrl+Shift+W` cerrar pane, `Ctrl+Tab` / `Ctrl+Shift+Tab` siguiente/anterior tab, `Ctrl+Shift+B` alternar Files, `Ctrl+Alt+F` buscar en archivos, `Ctrl+S` guardar el archivo abierto en el editor del inspector, `Ctrl+Alt+←/→` redimensionar pane. Se conservan los atajos de copiar/pegar/buscar del terminal (`Ctrl+Shift+F` dentro de una terminal sigue abriendo la búsqueda de la terminal).
- Paleta `Ctrl+P`: filtra por etiqueta, atajo o palabras clave (p. ej. `split`, `terminal`, `tab`, `pane`), navega con ↑/↓, ejecuta con Enter o clic y cierra con Escape o clic fuera. Incluye nuevo terminal, splits del terminal enfocado dentro del mismo tab en las cuatro direcciones (`Split terminal right/down/left/up (same tab)`; izquierda/arriba insertan el pane antes del enfocado y no tienen atajo por defecto), cerrar pane/tab, zoom, foco siguiente/anterior, tabs, añadir proyecto, alternar Files, buscar en archivos, guardar archivo y refrescar workspace.
- Modales (paleta, alta de proyecto y confirmación de cierre): fondo `rgba(0, 0, 0, 0.5)` que oscurece sin ocultar la app; panel elevado `#202126` con borde y sombra; clic fuera o Escape cierran y devuelven el foco. El scrim no usa un color opaco (corrige el `0x88000000` mal interpretado como RGB).

## Persistencia del workspace `sasori`

- Documento opaco `sasori` del core (`doc.get`/`doc.set`) con `version: 1`: proyectos, spaces, tabs, árbol de panes con terminal, foco, zoom, space/tab activa, visibilidad de Files y anchos de la sidebar izquierda y del inspector derecho (`sidebar_width`, `files_width`, `search_width`, `editor_width`). Las escrituras usan la versión optimista del documento; un conflicto recarga el documento y los eventos `doc` de otros clientes refrescan el estado.
- Al conectar, al volver a activar la ventana y al recibir un evento `doc`, se relee el documento. Al reconectar se reconcilia con los terminales vivos: se adoptan raíces nuevas, se quitan panes/tabs de terminales desaparecidos y se conservan asociaciones válidas.
- El documento no guarda contenido de terminal ni credenciales; solo layout y referencias a direcciones del core.

## Compatibilidad y documento en el Corte 2

`just compat` cubre handshake/attach/streams/eventos, core detenido y reiniciado conservando terminales, recuperación tras eventos perdidos y documentos `doc.get`/`doc.set` con conflicto de versión y evento de documento. El documento propio es `sasori`; la app oficial conserva su documento `herdr-app`. Los métodos nuevos usados por Sasori (`terminal.kill`, `doc.get`, `doc.set`) existen desde 0.1.12; `machine.list` se trata como opcional en cores muy viejos.

## Idioma de la interfaz

Inglés, como las pantallas del diseño.

## Color y tipografía (G13, G14, G15)

`src/theme.rs` separa los tokens declarados de los colores observados en las capturas (provisionales). Solo tema oscuro. **Por defecto todo el proyecto usa JetBrains Mono a 14 px con interlineado 1.4**; la fuente está incluida en `assets/fonts/JetBrainsMono-Variable.ttf` (OFL), por lo que no hace falta instalarla con winget. El terminal usa la misma familia por defecto (14 px, altura de línea 1.4) y la paleta ANSI es la del tema `graphite` de herdr-app.

## Marcas (G11)

Icono provisional propio (`scripts/make_icon.py`). No se incluyen logos de agentes.

## WSL

El soporte heredado de WSL se conserva sin activar.

