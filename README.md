# Sasori

Front-end nativo de escritorio (Rust + GPUI) para [herdr-core](https://github.com/herdrdev/herdr-core). Plataforma principal: Windows 11 ARM64.

**Estado:** en desarrollo (Corte 1). Lista, adjunta y crea terminales del core; todavía no tiene instalador.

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
```

Los builds de desarrollo nunca usan tu core ni tu configuración reales.

## Documentación

- [Plan de implementación](docs/plan-implementacion.md)
- [Decisiones](docs/decisiones.md)
- [Cambios respecto a upstream](docs/upstream.md)

## Flujo de trabajo

Git flow: `main` para versiones publicadas, `develop` como integración, ramas `feature/*` con PR hacia `develop`, `release/*` y `hotfix/*` hacia `main`.
