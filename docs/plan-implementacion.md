# Plan de implementación

Sasori es un fork de [`herdrdev/herdr-app`](https://github.com/herdrdev/herdr-app) `v0.1.21` (Apache-2.0). Conserva el host de terminal (GPUI + libghostty-vt) y el cliente de herdr-core; el chrome de la app original (mods JavaScript) se elimina y se reescribe en Rust. El diseño aprobado está en `../design/`.

Documentos relacionados: [spike de compilación](spike-compilacion.md), [decisiones](decisiones.md), [cambios respecto a upstream](upstream.md).

## Arquitectura

Cuatro capas con dependencias hacia adentro:

| Capa | Ubicación | Responsabilidad |
|---|---|---|
| Protocolo | `crates/sasori-protocol` | Handshake, transporte `hc connect`, tipos generados desde `hc schema`, compatibilidad y mapeo a dominio. Único lugar que conoce el protocolo. |
| Dominio | `crates/sasori-domain` | Stores con IDs estables y cambios incrementales. Sin UI ni protocolo. |
| Servicios | `src/services`, `src/git.rs`, `src/files.rs` | Descubrimiento del core, conexión y reconexión, persistencia; git por CLI, filesystem, watcher; luego GitHub e IA. Fuera del hilo de UI, cancelables y por generación. |
| Vistas | `src/views`, `src/terminal`, `src/theme` | Input, estado de presentación y dibujo. Sin procesos, red ni disco. |

El host de terminal heredado queda detrás de un adaptador para poder sincronizar con upstream (ver [upstream.md](upstream.md)).

## Cortes

Cada corte termina ejecutable, probado y usable.

### Corte 1: esqueleto y contrato

- Identidad propia (nombre, app ID, home, ejecutable, instalador) sin tocar la instalación oficial.
- Build nativo ARM64.
- Adaptador de protocolo con puerta de compatibilidad (generación, versión, métodos).
- Vista mínima: listar, adjuntar y crear terminales.
- Estados de conexión (G01).
- Suite de compatibilidad contra un core aislado: handshake, attach, streams, eventos, reconexión, core reiniciado y eventos perdidos.

### Corte 2: workspace diario (pantallas 01, 05–08)

Sidebar de máquinas, folders, proyectos, worktrees, agentes y subagentes; resúmenes incrementales; tabs, splits, foco, zoom y cierre con confirmación; persistencia en el documento `sasori`; atajos y paleta; refresco al reconectar. Gaps G02–G05.

### Corte 3: Files (pantallas 03, 09)

Árbol en memoria y virtualizado, `ignore` + `notify`, búsqueda, symlinks y junctions, visor y edición con guardado atómico que rechaza sobrescribir cambios externos, editor externo. Gap G06.

### Corte 3.5: editor nativo

Dock de editor junto al árbol, sintaxis con `syntect`, números de línea y estado, búsqueda interna, ir a línea, guardado atómico que rechaza sobrescritura externa, editor externo y comandos de paleta. Extiende G06.

### Corte 4: Changes y commit con IA (pantallas 02, 04, 10-13)

Estado de git por CLI en segundo plano, stage/unstage, diffs bajo demanda y cancelables, commit, commit & push, push y mensaje asistido con selector de proveedor. La IA nunca confirma el commit. Gaps G07 y G09.

### Corte 5: flujos secundarios (pantalla 14 y G10)

Selector de rama, worktrees desde rama/issue/PR/nombre, espacios desde carpeta, notas, issues y PRs, hover cards, folders y orden, máquinas remotas, settings, dormir/despertar, puertos y recursos, límites de uso, notificaciones.

### Corte 5.5: notificaciones nativas, integraciones de agentes e instalador

Toasts nativos del OS (GPUI `SystemNotification`) para `blocked`/`error`/`done` con reglas de foco, dedupe por terminal, clic que abre el terminal, ajustes persistentes y notificación de prueba. Integraciones instalables desde Settings para Claude Code, OpenCode y GitHub Copilot que reportan estado por OSC 7501 mediante `sasori-agent-hook.exe`; detección de Copilot. Instalador Windows autocontenido que incluye Sasori, el helper y `herdr-core` (ARM64, y x64 si el toolchain lo permite), con desinstalador y release portable.

## Definición de terminado

- Tests unitarios, de integración contra `hc` y de UI del corte en verde.
- Verificación reproducible de que no hay I/O en el hilo de UI.
- Sin reconstrucciones completas ante eventos locales.
- Instala, abre y se usa en Windows 11 ARM64.
- Matriz de cores en verde y chequeo de esquema automatizado.
- Cada gap tocado, documentado en [decisiones.md](decisiones.md).
