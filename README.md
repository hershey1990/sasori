# Sasori

Native Windows desktop app for `herdr-core`: terminals, projects, files, Git and AI agents.

![Platform](https://img.shields.io/badge/platform-Windows%2011%20(ARM64%20%7C%20x64)-0078D4)
![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)
![Release](https://img.shields.io/github/v/release/hershey1990/sasori?display_name=tag)

Sasori is a native desktop front-end for [`herdr-core`](https://github.com/herdrdev/herdr-core), written in Rust with GPUI. It keeps terminal sessions, projects, files and Git in one keyboard-friendly workspace and runs locally on Windows 11.

It is a fork of [`herdrdev/herdr-app`](https://github.com/herdrdev/herdr-app) `v0.1.21` with the original JavaScript mod shell replaced by a native Rust workspace UI. Sasori is not an official Herdr product.

## Table of Contents

- [Features](#features)
- [Install](#install)
- [Usage](#usage)
- [Configuration](#configuration)
- [Build from source](#build-from-source)
- [Project layout](#project-layout)
- [Documentation](#documentation)
- [Contributing](#contributing)
- [Maintainers](#maintainers)
- [Acknowledgements](#acknowledgements)
- [License](#license)

## Features

- **Workspace sidebar**: folders, projects, worktrees, agents and subagents, with drag-and-drop reordering and project/folder assignment. Project rows show live Git change counts, and project hover cards show the branch, working tree summary and GitHub links when the repository has a GitHub remote. Folded projects show compact agent icons with live status under the project name.
- **Terminals**: tabs, resizable splits, focus and zoom controls, command palette, keyboard shortcuts and workspace persistence in the `sasori` document of `herdr-core`.
- **Files and editor**: lazy file tree, search in files, native editor with syntax highlighting for code and common config formats, line numbers, in-file search, go to line, atomic saves and external-editor opening.
- **Git and GitHub**: staged/unstaged changes with diffs, stage/unstage, commit, commit & push, history, worktrees from branch/issue/PR/name and GitHub issues/PRs when the `gh` CLI is available. Project hover cards list open, merged/closed and suggested GitHub links, and try the other authenticated `gh` accounts when the active account cannot see the repository; non-GitHub remotes hide the GitHub links panel. Commit messages can be drafted with an offline local provider or an installed AI CLI; Sasori never confirms a commit for you.
- **Agents**: detects Claude Code, Codex, OpenCode, GitHub Copilot, Pi and Antigravity CLI (`agy`); optional status integrations for all six report state via OSC 7501, including Pi/Oh My Pi extensions and Antigravity hooks/status line.
- **Notifications**: native OS toasts for blocked, error and done states, with focus-aware rules, click-to-open-terminal and configurable preferences.
- **Windows packaging**: self-contained ARM64 and x64 installers with bundled `herdr-core`, portable ZIP archives, shortcuts and an uninstaller.

## Install

Download the installer for your architecture from the [latest release](https://github.com/hershey1990/sasori/releases/latest):

- `Sasori-<version>-windows-arm64-setup.exe` — Windows 11 ARM64
- `Sasori-<version>-windows-x64-setup.exe` — Windows 11 x64
- `Sasori-<version>-windows-<arch>-portable.zip` — portable build

```powershell
# Example: download the ARM64 installer with the GitHub CLI
gh release download --repo hershey1990/sasori --pattern "Sasori-*-windows-arm64-setup.exe"
.\Sasori-<version>-windows-arm64-setup.exe
```

The installer copies `Sasori.exe`, `sasori-agent-hook.exe` and `herdr-core.exe` into `%LOCALAPPDATA%\Programs\Sasori`, creates Start Menu and Desktop shortcuts, and registers an uninstaller in Windows Settings → Apps.

The installer supports `--silent` and `--no-launch` for unattended installs. To use a different core binary, set `SASORI_CORE`.

## Usage

Launch Sasori from the Start Menu. Add a project or folder from the sidebar, then open terminals, worktrees and agents from the project context menu.

- **Files** shows the project tree, file search and the built-in editor.
- **Changes** shows Git state, diffs, commit actions and history.
- **Settings** configures notifications, terminal preferences and agent integrations.
- **Notifications** lists recent agent alerts and opens the related terminal when clicked.

All workspace state is stored in `herdr-core`; Sasori does not modify your existing Herdr configuration.

## Configuration

Sasori stores its own settings in `%APPDATA%\Sasori` unless `SASORI_HOME` is set.

| Setting | Purpose |
|---|---|
| `SASORI_HOME` | Use an isolated Sasori home and core session. |
| `SASORI_CORE` | Use a specific `herdr-core` binary instead of the bundled one. |

Native notifications and their focus rules are configured in **Settings**. Agent integrations are opt-in: install, update or remove them from **Settings → Agent integrations**. Existing hooks and extensions are preserved, JSON config backups are written as `.sasori.bak`, and managed entries are marked so they can be removed cleanly. After installing Codex hooks, approve the new hooks at Codex's startup review.

## Build from source

Requirements: Windows 11, Rust `1.95.0` (pinned in `rust-toolchain.toml`), Visual Studio 2022 Build Tools with C++, Windows SDK, Zig, LLVM/libclang for ARM64, `cargo-deny` and [`just`](https://github.com/casey/just). Toolchain details and known issues are in [docs/spike-compilacion.md](docs/spike-compilacion.md).

```powershell
git submodule update --init --depth 1
just build
just dev          # run against an isolated core and home under .dev/
just test
just compat       # integration tests against a private herdr-core
just install      # build release and install for the current user
just package arm64
just package x64
just deny
just schema-check
```

Development and tests never use your real Herdr core, terminals or agent configuration; they run in isolated `.dev/` homes.

## Project layout

| Path | Contents |
|---|---|
| `src/` | Application shell, terminal host, services and UI views |
| `crates/sasori-protocol` | `herdr-core` protocol client and compatibility layer |
| `crates/sasori-domain` | Workspace domain model |
| `crates/ghostty-sys` | Ghostty/libghostty-vt bindings |
| `scripts/` | Build, packaging and Windows installer scripts |
| `docs/` | Architecture notes, decisions and implementation history |
| `licenses/` | Third-party license texts and notices |

## Documentation

- [Architecture and decisions](docs/decisiones.md)
- [Changes from upstream](docs/upstream.md)
- [Windows build notes](docs/spike-compilacion.md)
- [Current development notes](docs/continuar.md)

## Contributing

Issues and pull requests are welcome on [GitHub](https://github.com/hershey1990/sasori/issues).

Git flow is used: `main` holds released versions, `develop` is the integration branch, `feature/*` branches open PRs into `develop`, and `release/*` or `hotfix/*` branches open PRs into `main`. Run `just test` before opening a pull request and keep development isolated with `just dev`.

## Maintainers

- Gershell Lopez — [@hershey1990](https://github.com/hershey1990)

## Acknowledgements

Sasori is based on [`herdrdev/herdr-app`](https://github.com/herdrdev/herdr-app) `v0.1.21`. Thanks to the Herdr, GPUI and Ghostty authors for their work. Bundled components and their licenses are listed in [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES).

## License

Licensed under the [Apache License 2.0](LICENSE). See [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES) and [`licenses/`](licenses/) for bundled third-party components.
