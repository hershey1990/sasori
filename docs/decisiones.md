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

`0.1.12` (upstream admite `0.1.11`). En 0.1.11, `hc server status` arranca un core detenido, y Sasori lo usa para saber si está corriendo sin arrancarlo. Verificado con la suite `just compat` en 0.1.12 y 0.1.23.

## Ventana y layout (G02, G05)

Corte 1: barra de título nativa de Windows, sidebar fijo de 228 px, un solo pane, ventana mínima 720 × 480. Tabs, splits y la barra de título del diseño son del Corte 2.

## Interacción (G04)

Botones con hover y estado deshabilitado. Foco de teclado visible y orden de tabulación quedan para el Corte 2. Atajos heredados de herdr-app: `Ctrl+Shift+T` (nuevo terminal), `Ctrl+Shift+C/V`, `Ctrl+Shift+F`.

## Idioma de la interfaz

Inglés, como las pantallas del diseño.

## Color y tipografía (G13, G14, G15)

`src/theme.rs` separa los tokens declarados de los colores observados en las capturas (provisionales). Solo tema oscuro. UI en Segoe UI (incluida en Windows, no se redistribuye); terminal en Cascadia Code si está instalada, si no en JetBrains Mono incluida (OFL). La paleta ANSI es la del tema `graphite` de herdr-app.

## Marcas (G11)

Icono provisional propio (`scripts/make_icon.py`). No se incluyen logos de agentes.

## WSL

El soporte heredado de WSL se conserva sin activar.
