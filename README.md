# Sasori

Front-end nativo de escritorio (Rust + GPUI) para [herdr-core](https://github.com/herdrdev/herdr-core). Plataforma principal: Windows 11 ARM64.

**Estado:** Cortes 2, 2.5, 3, 3.5 y 4 completados. Sidebar de máquinas/proyectos/worktrees/agentes, tabs, splits redimensionables, foco, zoom, paleta, atajos y persistencia del workspace en el documento `sasori` del core; panel Files con árbol perezoso, menú contextual (crear, renombrar, borrar, cortar/copiar/pegar, copy path, revelar en Explorer, abrir en terminal y scratch), búsqueda en archivos y editor nativo en un dock propio junto al árbol, con resaltado de sintaxis, números de línea, búsqueda interna, ir a línea, guardado atómico y rechazo de sobrescritura externa. El inspector Changes muestra staged/unstaged con estadísticas, stage/unstage, Publish/Push, historial, borrador de commit asistido con selector de proveedor (Local sin conexión o CLIs instalados), Commit staged y Commit & Push; los diffs se abren en una pestaña `Uncommitted changes` con vista dividida, carga cancelable y acciones por archivo. La IA nunca confirma el commit. Próximo: Corte 5 (flujos secundarios).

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
