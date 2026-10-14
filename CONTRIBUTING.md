# Contributing to Seiton

Seiton uses [GitHub flow](https://docs.github.com/en/get-started/using-github/github-flow):
`main` is always releasable, all work happens on short-lived branches, and every change lands
through a pull request. Releases are cut by hand (see "Releases" below).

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
   - No workflow runs on pull requests by default. Run fmt, clippy and the tests locally, or
     start the CI workflow by hand on the branch (Actions > CI > Run workflow).
5. **Merge with "Squash and merge"** once the change has been checked and tried in the
   locations the PR lists. The branch is deleted automatically. Merging does not release.

## Releases

Nothing is released automatically. To release, run **Actions > Release > Run workflow** on
branch `main` with a version, for example `0.2.0`.

The workflow refuses a version that is not `major.minor.patch` or that is already released. It
runs fmt, clippy and the tests on the Windows runner and builds the installer and the portable
zip there. On GitHub-hosted runners it builds the Linux packages (`ubuntu-22.04`: AppImage,
`.deb` and tarball, x86_64) and the macOS `.dmg` (`macos-14`, Apple silicon); untick
**linux** or **macos** when starting the run to skip them (they use Actions minutes, macOS at
10x). Once every enabled build succeeded it publishes release `v<version>` with all packages,
marked latest (Seiton's update check reads it). The version is stamped into the binary at
build time; the workspace `Cargo.toml` version is not used for releases.

Packaging scripts, runnable locally on the matching OS after `cargo build --release -p seiton`:

- `scripts/package_linux.sh target/release/seiton <version> dist`: tarball and `.deb` (needs
  `dpkg-deb`), plus an AppImage when `appimagetool` is on `PATH` or in `$APPIMAGETOOL`. The
  desktop entry is `packaging/linux/seiton.desktop`; the icons come from `assets/icon/` (the
  desktop entry, icon and window app id are all `seiton`).
- `scripts/package_macos.sh target/release/seiton <version> dist`: `Seiton.app`
  (`packaging/macos/Info.plist`) in a `.dmg`.

macOS signing and notarization are optional and switch on when these repository secrets exist:
`APPLE_CERTIFICATE_P12` (base64 Developer ID Application certificate),
`APPLE_CERTIFICATE_PASSWORD`, `MACOS_SIGNING_IDENTITY` (for example
`Developer ID Application: Name (TEAMID)`), and for notarization `APPLE_ID`, `APPLE_TEAM_ID`
and `APPLE_APP_PASSWORD` (an app-specific password). Without them the app is ad-hoc signed and
macOS asks for confirmation (right click > Open) the first time.

Between releases nothing compiles the app automatically, so a broken `main` shows up at the
next release (or the next manual CI run), not at merge time.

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

The Linux CI job runs on GitHub-hosted `ubuntu-latest` when CI is started by hand. To skip it
(to save Actions minutes), set the repository variable `HOSTED_LINUX` to `off`
(`gh variable set HOSTED_LINUX --body off`). The Windows job also runs fmt and clippy.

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
