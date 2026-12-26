---
name: sasori-project
description: Use for any work on Sasori, the native desktop front-end for herdr-core. Establishes repository paths, design handoff rules, the pinned GPUI/herdr-app stack, herdr-core boundaries, performance invariants and skill precedence. Read before architecture, dependency or UI work.
---

# Sasori project context

Sasori is a native Rust/GPUI desktop front-end for `herdr-core`. It is not a web app, a new terminal runtime or a mod pack. The application is developed in this directory (`app/`); the approved design handoff lives in `../design/` and must not be edited by application work.

The root directory is named `sarori-multiplexor` (with an `r`). That is a filesystem typo, not the product name. The product is **Sasori**.

## Read first

- `../design/README.md` — scope, revision, screen list and limits.
- `../design/manifest.json` — screens, node IDs, slices and state gaps.
- `../design/GAPS.md` — mandatory before implementing any slice.
- `../design/tokens.json`, `../design/components.md`, `../design/flows/recorridos.md`.
- Only the `../design/screens/` images for the slice being implemented.

The versioned handoff is the implementation reference. FigCraft is the live reference; use its MCP read-only only when available, and never as a build/runtime dependency. Missing design states are normal: make a conservative native decision, log it in `docs/decisiones.md` with the gap ID, and do not redesign the product.

## Stack precedence

- Start from the `herdr-app` fork pinned for this project. Do not replace GPUI with egui, Tauri, Electron or a web view.
- The installed `gpui-kit` and `gpui-kit-design-guides` skills describe the current public `gpui-kit` (1.x) and its own GPUI release. Sasori runs on the pinned `herdr-app` fork. Use those skills for design principles, testing ideas and GPUI concepts, but verify every crate, module path and API in this repository before following an example. Do not add or upgrade GPUI, `gpui-kit`, or a component library because a skill example imports it.
- The fork vendors only part of `gpui-kit` today. If a component is not vendored, either vendor a revision compatible with the same GPUI or draw the rows on the existing virtualized primitives. Never introduce a second GPUI.
- Do not reuse GPL-3.0-or-later Zed UI crates (`project_panel`, `git_ui`, `editor`, `ui`, `worktree`, and related crates) without an explicit licensing decision.

## Hard boundaries

- All terminal, agent, machine, event and workspace-document state comes from `herdr-core` through its documented API. Keep protocol knowledge in one adapter. Never import core internals or fork the core.
- The core is the source of truth for terminals, statuses and workspace documents; Sasori owns folders, notes, preferences and derived caches. One writer per piece of state.
- No mod runtime and no QuickJS in Sasori.
- UI thread does only input, presentation state and drawing. Git, GitHub, filesystem, processes, network and parsing run in background services.
- No full-tree rebuild on a local event: agent ticks update their row and ancestor summaries; file/git bursts coalesce into one refresh; stale async results are discarded by generation.
- Everything is machine-aware. Never treat a remote path as local.
- Tests and development builds use an isolated app home and core session. Never touch `~/.config/herdr-app`, the user's real core or its terminals.

## Installed skills

- `ub-mode` — change discipline: make it work, make it right, follow practice.
- `test-driven-development`, `systematic-debugging`, `verification-before-completion` — daily development workflow.
- `rust-best-practices` — Rust idioms, ownership, errors, performance.
- `gpui-kit`, `gpui-kit-design-guides` — GPUI reference, subject to the stack precedence above.
- `sasori-project` — this file.
