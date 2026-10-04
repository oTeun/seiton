# AGENTS.md

Instructions for coding agents (Claude Code, Codex, T3 Code threads, ...) working on Seiton.
Humans: the same rules live in more detail in [CONTRIBUTING.md](CONTRIBUTING.md) and
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Read both before larger changes.

## What this is

Seiton is an offline-first desktop anime tracker in Rust: a Cargo workspace with a GPUI app
(`app/`, binary `seiton`) and library crates under `crates/`. Windows first, Linux supported.
Feature ids such as `LIST-04` or `TOR-07` come from `docs/FEATURES.md`; product decisions are in
its "Decisions" section.

## Build machine rules (read first)

Agents often run on a small shared VPS (`iplay`: few CPUs, limited RAM and disk) with several
threads at once, each in its own git worktree with its own `target/`. A full build of the GPUI
app takes several GB of disk per worktree, and its link step can exhaust memory and freeze the
whole machine. That happened on 2026-10-03.

- **Do not run `cargo build`, `cargo run`, `cargo test --workspace` or `cargo clippy --workspace`
  on the VPS.** These compile `app` and gpui. CI no longer runs on pushes or PRs; the app is
  checked when a release is cut or when the CI workflow is started by hand (Actions > CI >
  Run workflow).
- Local checks that are fine: `cargo fmt --all`, plus `cargo check`, `cargo test` and
  `cargo clippy` **scoped to the gpui-free crates you changed**, for example
  `cargo test -p seiton-torrent` or `cargo clippy -p seiton-matching --all-targets -- -D warnings`.
  Never pass `-p seiton` or `-p seiton-ui`.
- Run one cargo command at a time. Do not start parallel builds across worktrees.
- Do not copy or share `target/` directories between worktrees, and do not set a shared
  `CARGO_TARGET_DIR`. Parallel threads would block on each other's build lock.
- If `uptime` shows a load average far above the CPU count, or `free -h` shows little available
  memory, wait for CI instead of compiling.
- On a real dev machine (not the VPS) the full commands in CONTRIBUTING.md are fine.

## Workflow

GitHub flow; see CONTRIBUTING.md for the full version.

1. Work from an issue. Branch from up-to-date `origin/main` as `<type>/<issue>-<slug>`
   (`feat/12-anime-page`, `fix/15-settings-width`, `chore/...`, `docs/...`).
2. Keep each PR to one issue. When several PRs touch the same files (settings cards, Now Playing,
   ...), merge them one after another and rebase the rest. Do not stack conflicting branches.
3. PR description: `Closes #<issue>` and a **"How to test"** section naming every place in the app
   where the change can be tried by hand (page > control > menu path), or "Not user-visible: ..."
   when there is nothing to see.
4. The checks are `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`
   and `cargo test --workspace`. They run when CI is started by hand and before every release.
   Fix failures. Do not weaken lints or skip tests.
5. Merge with **squash and merge**. Merging does not release: releases are cut by hand with a
   chosen version (CONTRIBUTING.md, "Releases"). `main` must still always be releasable.
6. When a task spans many issues (for example an overnight batch), finish with a written report:
   each issue, its PR, CI status, whether it was merged, and anything left over.

## Architecture rules

- Pure logic (no IO, no gpui) in `seiton-core`, `seiton-parse` and `seiton-matching`. IO goes in
  the service crates. gpui only in `seiton-ui` and `app`. OS-specific code only in
  `seiton-platform`. No crate below `app` may depend on gpui.
- Offline-first: SQLite is the source of truth. Every user edit goes through the store
  (`Store::apply_edit`) and the sync queue. A missing network is a normal state, not an error.
- Schema changes are new migrations in `seiton-store`. Never edit an existing migration.
- Secrets: the AniList token lives in the OS keyring, never on disk or in logs. Never commit the
  AniList client secret (CI injects it as `SEITON_ANILIST_CLIENT_SECRET`).
- UI: use the theme tokens from `seiton_ui::theme`. Text sizes via
  `.text_size(ui_size(layout::TEXT_*))`, never `px()` for text.
- Performance budgets: cold start < 400 ms, < 120 MB RSS with 1000 entries, release exe < 30 MB
  (the release workflow fails above it). No polling timers in the UI.
- After changing dependencies, regenerate `THIRD_PARTY_NOTICES.md` with
  `python scripts/crate_notices.py`.
- Rust is pinned in `rust-toolchain.toml`. Bump it only in its own PR.

## Code style

- Follow `rustfmt` and clippy with `-D warnings`. Match the surrounding code's naming and comment
  density. Reference feature ids in comments where they help.
- Put unit tests next to the logic. Pure crates must stay headlessly testable.
- Tests that hit the network or a real mpv are `#[ignore]`d (`feeds_alive`, `mpv_live`). Keep new
  ones that way.

## Reference sources

Behaviour is ported from Taiga, Seanime/habari and Zeron. Check `docs/recon/` first: it already
quotes the relevant constants and algorithms with source paths. Clone the upstream repos outside
this repository only if you need more (commands in CONTRIBUTING.md).
