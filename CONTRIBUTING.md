# Contributing to Seiton

Seiton uses [GitHub flow](https://docs.github.com/en/get-started/using-github/github-flow):
`main` is always releasable, all work happens on short-lived branches, and every change lands
through a pull request.

## Workflow

1. **Pick or open an issue.** All planned work is tracked in
   [GitHub issues](https://github.com/oTeun/seiton/issues); `docs/FEATURES.md` holds the feature
   ids (`LIST-04`, `TOR-07`, ...) that issues and code comments refer to.
2. **Branch from `main`.** Name it `<type>/<issue>-<slug>`, for example
   `feat/12-anime-page`, `fix/15-settings-width`, `chore/20-pin-toolchain`, `docs/...`.
3. **Commit small, focused changes.** Reference the feature id in code comments where it helps.
4. **Open a pull request early** (a draft is fine) with `Closes #<issue>` in the description.
   - CI runs fmt, clippy (`-D warnings`) and the tests on Linux and Windows.
   - The release workflow builds a **test installer** for the PR and posts a link in a PR
     comment (prerelease `pr-<number>`, rebuilt on every push, deleted when the PR closes).
5. **Merge with "Squash and merge"** once CI is green and the change has been tried from the
   test installer. The branch is deleted automatically.
6. **Every merge to `main` is released**: the workflow publishes `v<major>.<minor>.<run>` with
   the installer and the portable zip and marks it latest. Bump `major.minor` in the workspace
   `Cargo.toml` for notable releases; the patch number is the workflow run number.

## Building and checking locally

Requires stable Rust 1.95 or newer (the GPUI fork needs it). On Linux install the GPUI system
packages listed in the README first.

```sh
cargo run -p seiton -- --debug                 # run (logs startup stages)
cargo run -p seiton -- --data-dir <dir>        # run on a separate data folder
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI uses the latest stable toolchain, whose clippy can be newer than yours; if CI flags a lint
you don't see locally, run `rustup update stable`.

Useful dev tools:

- `cargo run -p seiton-sync --example seed -- <dir>` fills a data folder from AniList search
  (`--bulk N` for performance runs).
- `cargo test -p seiton-torrent --test feeds_alive -- --ignored` checks the live torrent feeds.
- `cargo test -p seiton-player --test mpv_live -- --ignored` drives a real mpv.

## Installer

`installer/seiton.iss` is an Inno Setup 6 script: a per-user install into
`%LOCALAPPDATA%\Programs\Seiton` with Start menu shortcut (AppUserModelID `Seiton.Seiton`, used
by notifications). Build it locally with

```sh
cargo build --release -p seiton
iscc /DAppVersion=0.1.0 /DSourceDir=<folder with seiton.exe, LICENSE, THIRD_PARTY_NOTICES.md, README.md> /DOutputDir=dist installer\seiton.iss
```

## Architecture and rules

Read `docs/ARCHITECTURE.md` and `docs/HANDOVER.md` first. In short:

- Pure logic in `seiton-core`/`seiton-parse`/`seiton-matching`; IO in the service crates;
  gpui only in `seiton-ui` and the app. OS-specific code only in `seiton-platform`.
- Offline-first: every edit goes through the store and the sync queue.
- The AniList token lives in the OS keyring, never on disk; never hardcode a client id.
- UI: Zeron theme tokens from `seiton_ui::theme`; text sizes via
  `.text_size(ui_size(layout::TEXT_*))`, never `px()` for text.
- Budgets: cold start < 400 ms, < 120 MB RSS with 1000 entries, release exe < 30 MB
  (the release workflow fails above 30 MB).
- After changing dependencies, regenerate `THIRD_PARTY_NOTICES.md` with
  `python scripts/crate_notices.py`.
