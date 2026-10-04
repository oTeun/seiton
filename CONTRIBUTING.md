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
   - Every PR description has a **"How to test"** section listing where in the app a user can
     try each added, changed or fixed behaviour by hand: the page or window, and the control,
     menu or shortcut to use (for example "Anime List > right-click > Batch edit > Date
     started > Pick a date..."). Name every location the change affects, not only the main
     one. Changes with no user-visible effect say so (for example "Not user-visible: CI only").
   - CI runs fmt, clippy (`-D warnings`) and the tests on Linux and Windows.
   - The release workflow builds a **test installer** for the PR and posts a link in a PR
     comment (prerelease `pr-<number>`, rebuilt on every push, deleted when the PR closes).
     A test build keeps its data in `<data dir>/test-builds/pr-<number>/`, copied from the
     main data on its first start, so it never migrates the installed Seiton's database and
     can run next to it. Delete that folder to start the test over from a fresh copy.
5. **Merge with "Squash and merge"** once CI is green and the change has been tried from the
   test installer in the locations the PR lists. The branch is deleted automatically.
6. **Every merge to `main` is released**: the workflow publishes `v<major>.<minor>.<run>` with
   the installer and the portable zip and marks it latest. Bump `major.minor` in the workspace
   `Cargo.toml` for notable releases; the patch number is the workflow run number.

## Building and checking locally

The Rust version is pinned in `rust-toolchain.toml`; rustup installs it on the first `cargo`
command. On Linux install the GPUI system packages listed in the README first.

```sh
cargo run -p seiton -- --debug                 # run (logs startup stages)
cargo run -p seiton -- --data-dir <dir>        # run on a separate data folder
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI uses the same pinned toolchain, so fmt and clippy give the same results locally and in CI.
To move to a newer Rust, bump `channel` in `rust-toolchain.toml` in its own pull request and fix
any new lints there.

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

## CI runner

The Windows CI job and the release build run on a self-hosted runner (labels `self-hosted`,
`windows`, `x64`), so they use no GitHub Actions minutes. Jobs queue until that machine is on.
It needs:

- the [GitHub Actions runner](https://github.com/oTeun/seiton/settings/actions/runners/new),
  installed as a service;
- rustup, the MSVC build tools and the Windows 10/11 SDK (gpui's `fxc.exe`);
- PowerShell 7 (`pwsh`), the GitHub CLI (`gh`) and Inno Setup 6
  (`winget install JRSoftware.InnoSetup`).

The checkout keeps `target/` between runs, so builds stay incremental. If it ever gets into a
bad state, delete `_work\seiton\seiton\target` in the runner folder.

The Linux job still runs on GitHub-hosted `ubuntu-latest`. When the account's minutes run out,
set the repository variable `HOSTED_LINUX` to `off` (`gh variable set HOSTED_LINUX --body off`)
to skip it. The Windows job also runs fmt and clippy, so those checks continue.

## Architecture and rules

Read `docs/ARCHITECTURE.md` first; product decisions are in `docs/FEATURES.md` ("Decisions"). In short:

- Pure logic in `seiton-core`/`seiton-parse`/`seiton-matching`; IO in the service crates;
  gpui only in `seiton-ui` and the app. OS-specific code only in `seiton-platform`.
- Offline-first: every edit goes through the store and the sync queue.
- The AniList token lives in the OS keyring, never on disk. Login uses Seiton's AniList client
  (id 15298, redirect URL `http://127.0.0.1:47653/callback`). Its secret is never committed:
  release builds get it from the `ANILIST_CLIENT_SECRET` repository secret through the
  `SEITON_ANILIST_CLIENT_SECRET` build-time variable and use the authorization code grant;
  builds without it use the implicit grant with the same client.
- UI: Zeron theme tokens from `seiton_ui::theme`; text sizes via
  `.text_size(ui_size(layout::TEXT_*))`, never `px()` for text.
- Budgets: cold start < 400 ms, < 120 MB RSS with 1000 entries, release exe < 30 MB
  (the release workflow fails above 30 MB). Last measured (2026-09, `seed --bulk 1000`):
  exe 16 MB; first frame 376-396 ms from `main` (~310 ms of it is gpui's D3D/DirectWrite
  init and window creation; `--debug` logs `startup:` stages); ~75 MB idle, ~105 MB after
  scrolling 501 cards.
- After changing dependencies, regenerate `THIRD_PARTY_NOTICES.md` with
  `python scripts/crate_notices.py`.

## Reference sources

Seiton ports behaviour from these projects; clone them outside the repo when you need them.
`docs/recon/` already quotes the relevant constants and algorithms with source paths (and has
Taiga's `res/menu.xml`, which shallow clones miss), so check it first.

```sh
git clone --depth 1 https://github.com/erengy/taiga    # src/v1 = legacy app, src/gui = Qt rewrite
git clone --depth 1 https://github.com/zeronsh/zeron   # MIT; design reference only
git clone --depth 1 https://github.com/5rahim/seanime  # internal/library/{scanner,anime}, internal/util/comparison
git clone https://github.com/5rahim/habari && git -C habari checkout v0.1.12
```
