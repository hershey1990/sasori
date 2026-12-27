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

- Ventana mínima 720 × 480 con barra de título propia de 34 px (`appears_transparent`): en la izquierda va la cabecera de la sidebar con `Sasori` (12 px Bold `#E2E4E8`) y el selector `space / rama` (11 px `#AEB3BB`, chevron de trazo); en el centro los tabs; a la derecha un área de arrastre y los controles Windows de 46 × 34 (`minimizar`, `maximizar`, `cerrar`) con áreas nativas `WindowControlArea`. La barra nativa de Windows se oculta para no duplicar `Sasori` y mantener la fila de 34 px de la pantalla 01; el título nativo sigue asignado para la barra de tareas. En Corte 1 solo había un pane; el Corte 2 añade tabs y splits.
- Sidebar fija de 228 px; panel Files de 240 px a la derecha. El panel Files se oculta automáticamente por debajo de 1000 px de ancho de ventana sin perder la preferencia guardada; `Ctrl+Shift+B` lo muestra u oculta.
- Tabs de 34 px de alto, entre 118 y 226 px de ancho, con el icono del agente o de terminal más el título vivo de la sesión; si el estado es bloqueado/error añaden ` · blocked` / ` · error`. La tab activa usa fondo `#292B30`, texto 11 px Semi Bold `#F0E7E1` y línea inferior de 2 px `#DA916E` (sin acento verde); las inactivas usan `#1C1D21`, texto 11 px `#B8BCC3`/`#C5C9CE` y separador `#303137`. Si no caben, las primeras posiciones quedan visibles, la activa siempre se muestra y el botón `More (N)` abre un menú con todas las tabs.
- El área central es un árbol de panes fila/columna: admite 1, 2, 3 y 4 panes (o más) anidando splits. Dividir en el mismo eje inserta un hermano; el tamaño inicial se reparte a la mitad del pane objetivo. Los divisores de 3 px se arrastran para redimensionar y los pesos se persisten; `Ctrl+Alt+←/→` ajusta el pane enfocado un 5 %. El redimensionado de la ventana reflowa los panes con `flex_grow`. Cada pane tiene fondo `#0E0F11` y borde de 1 px `#303137` (sin borde verde); su cabecera de 34 px es `#191A1D` con el icono del agente/terminal, el título de la sesión (`etiqueta · programa`, p. ej. `OpenCode · PowerShell`), y los controles de 24 px dividir, más acciones y cerrar.
- Foco visible: el pane enfocado tiene cabecera con título iluminado (`#F0E7E1`, o `#E7B398` en Claude) y el terminal recibe el foco; al pulsar un pane, cambiar de tab o cerrar un pane el foco pasa al pane vecino. Zoom muestra solo el pane enfocado y sigue el foco mientras está activo.
- Cerrar un pane con terminal pide confirmación indicando qué terminal(es) se terminarán en `herdr-core`; cerrar la última pane cierra la tab y deja la space sin tabs. Cerrar una tab enumera todos sus terminales antes de confirmar.
- Archivos (Corte 3) muestra por ahora el nombre y la carpeta del proyecto, la rama si existe y un aviso de que el árbol llega en el Corte 3; el botón de ocultar ya funciona.

## Sidebar, proyectos y agentes (G03)

- La sidebar se dibuja con una lista uniforme virtualizada y filas de descriptores cacheadas. Se reconstruye solo cuando cambia la estructura del workspace, los proyectos o la lista de terminales; un tick de estado/atención actualiza la fila visible sin reconstruir el documento ni las filas.
- Máquinas: `Local` siempre está presente; las máquinas remotas salen de `machine.list` cuando el core las conoce. Cada máquina agrupa sus proyectos.
- Proyectos/folders: se añaden explícitamente con el botón `+` o la paleta mediante un campo de ruta; se guardan en el documento `sasori` con nombre, carpeta y máquina. Un high-level project es también el folder de arranque de sus terminales. En segundo plano se consulta `git rev-parse` para mostrar rama y si es un worktree enlazado; nunca se ejecuta git en el hilo de UI.
- Agentes y subagentes: los terminales raíz se agrupan en su proyecto por ruta más larga (o por `parent` si son hijos) y se les asigna una tab automáticamente al reconciliar. Los hijos con `parent` se muestran indentados bajo su agente padre en la sidebar y no abren tab propia hasta que la persona los selecciona. El estado y palabras de atención usan los reportes OSC 7501 del core; no se usan logos de agentes (G11), solo punto de estado y palabra.
- Un proyecto se puede colapsar; el estado se persiste. Los proyectos sin terminales siguen visibles para poder lanzar uno nuevo en su carpeta.

## Sidebar visual (Corte 2.5; G02, G03, G04, G13, G14)

- La sidebar izquierda sigue las medidas de la pantalla 01 exportada en `raw/figcraft-inspection.json`: la cabecera de 34 px con `Sasori` + selector de space/rama (el espacio activo y su rama, truncado con elipsis; al pulsar abre un menú de spaces con su rama/proyecto y fila activa), la búsqueda de 208 x 30 (radio 5), la cabecera `PROJECTS` de 20 px con sus acciones, la lista y el pie de 67 px con `Settings` / `Help ?`.
- La lista usa `ListState` con medición variable. La tarjeta activa mide 212 px, tiene radio 10 y borde `#393B40`; la cabecera ocupa 65 px (título 11 px Semi Bold `#F1F2F4`, badge `primary` de 48 x 16 con fondo `#34363A`, rama y `N agents` de 10 px) y cada fila de agente mide 25 px con paso 26, radio 4 y selección `#383A3F`, con el icono en un slot de 17 px. Los colores nuevos (`#2A2C30`, `#969CA5`, `#A2A6AD`, etc.) son observados en la captura 01 y quedan provisionales como los demás (G13).
- Los iconos de UI son máscaras SVG monocromas propias en `assets/icons/sidebar/` teñidas con el color semántico. El logo de OpenCode se recreó como raster bitono propio (`opencode.png`, 11 x 14, `#E0E5EA` / `#9FA6AC` con el recorte superior) para conservar la forma y el contraste del handoff sin copiar el PNG original (G11). La detección usa `name`, `program`, título y `app` del estado: Claude (estrella naranja), OpenCode (logo bitono), Oh My Pi/`pi`/`omp` (π), Codex (rombo `#D5E4DD`), revisión (documento), otro agente con estado (robot) y terminal (prompt). Los agentes reconocidos de proyectos inactivos también muestran su icono; los terminales genéricos mantienen la fila compacta del diseño.
- Datos y nombres: la tarjeta y los worktrees toman el nombre de worktree/rama de sesión (cola de `feat/pane-focus` → `pane-focus`; carpeta si es worktree enlazado) para no repetir el nombre del proyecto; los tabs leen el nombre vivo del terminal (`name` o título) en cada render, de modo que un cambio de sesión/agente se refleja sin reconstruir el workspace. Las filas usan el `name`/título del terminal; la actividad relativa (`now`, `2m`, `1h`, `3d`) sale de `status_ms`/`created_ms` del core y, si hay atención, se muestra la palabra (`needs input` 9 px `#E5B980`, error `#FF9B9B`) en lugar del tiempo.
- Decisiones para huecos: los proyectos no llevan icono (solo el chevron de plegado del activo, el nombre y el contador); los iconos quedan reservados para los agentes. `primary` es una etiqueta visual de la space activa; el chevron de `N agents` es decorativo hasta que el diseño defina colapsar agentes; `Settings`, `Help ?` y la acción de lista de `PROJECTS` son visuales hasta que existan sus flujos (G10). `+` abre el alta de proyecto, la búsqueda abre la paleta y existe `Ctrl+Shift+P` como alias además de `Ctrl+P` (la etiqueta muestra `Ctrl ⇧ P` como el diseño). El selector de space/rama cierra con Escape, al elegir una opción o al abrir paleta/prompt/búsqueda; su menú provisional lista todos los spaces con proyecto/rama (G10). Los chevrones de proyecto y de cabecera de agentes usan el trazo en V de `chevron.svg` (`M0 0L3 3L6 0`, 1.3 px), no triángulos rellenos. Los worktrees inactivos se mapean a spaces del proyecto y sus agentes se ven al seleccionarlos; un proyecto inactivo muestra sus agentes directamente como en `sasori-docs`. El footer conserva 67 px y el borde superior de la captura.
- `git rev-parse` usa `--path-format=absolute` para comparar `--git-dir` y `--git-common-dir` en subcarpetas (antes una ruta relativa podía marcar un proyecto normal como worktree).

## Interacción, atajos y paleta (G04)

- Botones con hover y estado deshabilitado; las acciones que cambian el estado del core comprueban la conexión (`can_act`). Los campos de la paleta y del alta de proyecto tienen foco visible con borde de acento.
- Atajos globales: `Ctrl+Shift+T` nuevo terminal/tab, `Ctrl+P` / `Ctrl+Shift+P` paleta de comandos, `Ctrl+Shift+E` split derecha, `Ctrl+Shift+D` split abajo, `Ctrl+Shift+Z` zoom, `Ctrl+Shift+W` cerrar pane, `Ctrl+Tab` / `Ctrl+Shift+Tab` siguiente/anterior tab, `Ctrl+Shift+B` alternar Files, `Ctrl+Alt+←/→` redimensionar pane. Se conservan los atajos de copiar/pegar/buscar del terminal.
- Paleta `Ctrl+P`: filtra por etiqueta o atajo, navega con ↑/↓, ejecuta con Enter o clic y cierra con Escape o clic fuera. Incluye nuevo terminal, splits, cerrar pane/tab, zoom, foco siguiente/anterior, tabs, añadir proyecto, alternar Files y refrescar workspace.
- Modales (paleta, alta de proyecto y confirmación de cierre): fondo `rgba(0, 0, 0, 0.5)` que oscurece sin ocultar la app; panel elevado `#202126` con borde y sombra; clic fuera o Escape cierran y devuelven el foco. El scrim no usa un color opaco (corrige el `0x88000000` mal interpretado como RGB).

## Persistencia del workspace `sasori`

- Documento opaco `sasori` del core (`doc.get`/`doc.set`) con `version: 1`: proyectos, spaces, tabs, árbol de panes con terminal, foco, zoom, space/tab activa y visibilidad de Files. Las escrituras usan la versión optimista del documento; un conflicto recarga el documento y los eventos `doc` de otros clientes refrescan el estado.
- Al conectar, al volver a activar la ventana y al recibir un evento `doc`, se relee el documento. Al reconectar se reconcilia con los terminales vivos: se adoptan raíces nuevas, se quitan panes/tabs de terminales desaparecidos y se conservan asociaciones válidas.
- El documento no guarda contenido de terminal ni credenciales; solo layout y referencias a direcciones del core.

## Compatibilidad y documento en el Corte 2

`just compat` cubre handshake/attach/streams/eventos, core detenido y reiniciado conservando terminales, recuperación tras eventos perdidos y documentos `doc.get`/`doc.set` con conflicto de versión y evento de documento. El documento propio es `sasori`; la app oficial conserva su documento `herdr-app`. Los métodos nuevos usados por Sasori (`terminal.kill`, `doc.get`, `doc.set`) existen desde 0.1.12; `machine.list` se trata como opcional en cores muy viejos.

## Idioma de la interfaz

Inglés, como las pantallas del diseño.

## Color y tipografía (G13, G14, G15)

`src/theme.rs` separa los tokens declarados de los colores observados en las capturas (provisionales). Solo tema oscuro. UI en Segoe UI (incluida en Windows, no se redistribuye); terminal en Cascadia Code si está instalada, si no en JetBrains Mono incluida (OFL). La paleta ANSI es la del tema `graphite` de herdr-app.

## Marcas (G11)

Icono provisional propio (`scripts/make_icon.py`). No se incluyen logos de agentes.

## WSL

El soporte heredado de WSL se conserva sin activar.
