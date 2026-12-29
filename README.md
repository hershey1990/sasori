# Sasori

Front-end nativo de escritorio (Rust + GPUI) para [herdr-core](https://github.com/herdrdev/herdr-core). Plataforma principal: Windows 11 ARM64.

**Estado:** Cortes 2, 2.5, 3, 3.5, 4, 5 y 5.5 completados. Sidebar de máquinas/proyectos/worktrees/agentes, tabs, splits redimensionables, foco, zoom, paleta, atajos y persistencia del workspace en el documento `sasori` del core; panel Files con árbol perezoso, menú contextual (crear, renombrar, borrar, cortar/copiar/pegar, copy path, revelar en Explorer, abrir en terminal y scratch), búsqueda en archivos y editor nativo en un dock propio junto al árbol, con resaltado de sintaxis (incluye `.env`, `.yml`, `.htaccess` y formatos comunes de configuración), números de línea, búsqueda interna, ir a línea, guardado atómico y rechazo de sobrescritura externa. El inspector Changes muestra staged/unstaged con estadísticas, stage/unstage, Publish/Push, historial, borrador de commit asistido con selector de proveedor (Local sin conexión o CLIs instalados), Commit staged y Commit & Push; los diffs se abren en una pestaña `Uncommitted changes` con vista dividida, carga cancelable y acciones por archivo. La IA nunca confirma el commit. Corte 5.5: notificaciones nativas del OS (con reglas de foco, clic para abrir el terminal y ajustes), integraciones de estado para Claude Code, OpenCode y GitHub Copilot desde Settings, e instalador Windows autocontenido con `herdr-core` y helper de agentes incluidos.

## Instalación (release Windows)

El release incluye un instalador autocontenido por arquitectura:

- `Sasori-<version>-windows-arm64-setup.exe` (Windows 11 ARM64)
- `Sasori-<version>-windows-x64-setup.exe` (si el build x64 está disponible)

El instalador copia Sasori, `sasori-agent-hook.exe` y `herdr-core.exe` en `%LOCALAPPDATA%\Programs\Sasori`, crea accesos directos en Inicio/Escritorio y registra la desinstalación en Configuración → Aplicaciones. También se publica un ZIP portable. `SASORI_CORE` sigue permitiendo usar otro `hc`/`herdr-core` si se desea.

Las notificaciones nativas del OS se configuran en Settings (`Desktop notifications`, `Notify when an agent finishes`, `Only when Sasori is not looking at that terminal` y `Send test notification`). Las integraciones de estado para Claude Code, OpenCode y GitHub Copilot se instalan o quitan explícitamente desde Settings → Agent integrations.

Para generar los artefactos localmente: `just package arm64` o `just package x64`; salen en `dist/` con sus checksums `.sha256`. Para instalar desde el checkout: `just install`.

## Origen y licencia

Sasori es un fork de [herdrdev/herdr-app](https://github.com/herdrdev/herdr-app) `v0.1.21`, distribuido bajo [Apache-2.0](LICENSE) con sus avisos de terceros ([THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES)). No es un producto oficial de Herdr. Los archivos modificados respecto a upstream se listan en [docs/upstream.md](docs/upstream.md).

## Compilar y probar

Requisitos y problemas conocidos: [docs/spike-compilacion.md](docs/spike-compilacion.md).

```powershell
git submodule update --init --depth 1
just build
just dev      # core y home aislados en .dev\
just test
just compat   # pruebas contra un herdr-core privado
just install  # compila release e instala en %LOCALAPPDATA%\Programs\Sasori
just package  # genera ZIP portable e instalador setup.exe en dist/ (arm64 por defecto)
just deny
just schema-check
```

Los builds de desarrollo nunca usan tu core ni tu configuración reales.

## Documentación

- [Plan de implementación](docs/plan-implementacion.md)
- [Decisiones](docs/decisiones.md)
- [Cambios respecto a upstream](docs/upstream.md)

## Flujo de trabajo

Git flow: `main` para versiones publicadas, `develop` como integración, ramas `feature/*` con PR hacia `develop`, `release/*` y `hotfix/*` hacia `main`.
