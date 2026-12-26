# AGENTS.md

Instructions for coding agents (Claude Code, Codex, T3 Code threads, ...) working on Seiton.
Humans: the same rules live in more detail in [CONTRIBUTING.md](CONTRIBUTING.md) and
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md). Read both before larger changes.

## What this is

Seiton is an offline-first desktop anime tracker in Rust: a Cargo workspace with a GPUI app
(`app/`, binary `seiton`) and library crates under `crates/`. Windows first, Linux supported.
Feature ids such as `LIST-04` or `TOR-07` come from `docs/FEATURES.md`; product decisions are in
its "Decisions" section.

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
   and `cargo test --workspace`. CI runs them on Linux and Windows for every PR and before every release.
   Fix failures. Do not weaken lints or skip tests.
5. Merge with **squash and merge**. Merging does not release, but every Monday `main` goes
   out as a patch release (CONTRIBUTING.md, "Releases"), so it must always be releasable.
6. When a task spans many issues (for example an overnight batch), finish with a written report:
   each issue, its PR, CI status, whether it was merged, and anything left over.

## Architecture rules

- Pure logic (no IO, no gpui) in `seiton-core`, `seiton-parse` and `seiton-matching`. IO goes in
  the service crates. gpui only in `seiton-ui` and `app`. OS-specific code only in
  `seiton-platform`. No crate below `app` may depend on gpui.
- Offline-first: SQLite is the source of truth. Every user edit goes through the store
  (`Store::apply_edit`) and the sync queue. A missing network is a normal state, not an error.
- Schema changes are new migrations run through `seiton-store`'s shared migration runner:
  `crates/store/src/sql/` for core tables (`scope = 'store'`), or `crates/torrent/src/sql/`
  registered as the `torrent` migration set for torrent tables. Each set tracks its versions in
  `schema_version` under its own `scope`. Never edit an existing migration.
- Secrets: the AniList token lives in the OS keyring, never on disk or in logs. Never commit the
  AniList client secret (CI injects it as `SEITON_ANILIST_CLIENT_SECRET`).
- Before changing anything visible, read `.claude/skills/seiton-design/SKILL.md` and its images.
- UI: use the theme tokens from `seiton_ui::theme`. Text sizes via
  `.text_size(ui_size(layout::TEXT_*))`, never `px()` for text.
- Rounded corners: gpui clips to rectangles, so `.rounded(r).overflow_hidden()` does not round
  its children. Every child that reaches a rounded corner carries the radius itself: use
  `seiton_ui::clip` (`layer`, `pill_segment`, `inner_radius`, `corners_at` for `paint_image`).
- Performance budgets: cold start < 400 ms, < 120 MB RSS with 1000 entries, release exe < 30 MB, 35 on Linux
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

Behaviour is ported from Taiga, Seanime/habari and Zeron. The specs in `docs/specs/` and the
code comments name the upstream source paths. Clone the upstream repos outside this repository
when you need them (commands in CONTRIBUTING.md).
