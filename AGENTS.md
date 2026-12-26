# Sasori

Sasori is a native Rust/GPUI desktop front-end for `herdr-core`. Read the project skill before changing architecture, dependencies or UI:

- `.agents/skills/sasori-project/SKILL.md`

The approved design handoff is in `../design/`. Read `../design/README.md`, `../design/manifest.json` and `../design/GAPS.md` before implementing a slice. Do not modify `../design/` from application work.

Important: the installed `gpui-kit` skills document the current public gpui-kit 1.x. This project uses the GPUI and vendored gpui-kit revision pinned by its `herdr-app` fork. Use the skills for principles only and verify every API, crate and dependency against this repository. Never add a second GPUI runtime.

Development and test runs must use an isolated Sasori home and core session. Never touch the user's real Herdr configuration, core or terminals.
