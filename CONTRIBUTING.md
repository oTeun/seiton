# Contributing to Seiton

Seiton uses [GitHub flow](https://docs.github.com/en/get-started/using-github/github-flow):
`main` is always releasable, all work happens on short-lived branches, and every change lands
through a pull request. Releases go out weekly or by hand (see "Releases" below).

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
   - CI runs fmt, clippy and the tests on Linux and Windows for every pull request (see
     "CI"); it is quicker to run them locally first.
5. **Merge with "Squash and merge"** once the change has been checked and tried in the
   locations the PR lists. The branch is deleted automatically. Merging does not release.

## Releases

Every Monday at 05:17 UTC the Release workflow publishes `main` as the next patch version
(`0.3.0` > `0.3.1`) for Windows and Linux. It skips the week when nothing that ships changed since
the latest release (only docs or CI, for example). To pause it, remove `schedule` from
`release.yml`; disabling the whole workflow also blocks releases by hand.

For a minor or major version, or to release sooner, run **Actions > Release > Run workflow** on
branch `main` with a version, for example `0.2.0`, or from a terminal:

```sh
gh workflow run release.yml --ref main -f version=0.2.0
# test release: a GitHub pre-release, never offered by the update check
gh workflow run release.yml --ref main -f version=1.0.0-rc.1 -f prerelease=true
```

Tick **prerelease** for a test run. The release is then published as a GitHub pre-release and
not marked latest; Seiton's update check reads `/releases/latest`, which skips pre-releases, so
users are not offered it. A version with a suffix (`1.0.0-rc.1`) must be a pre-release. Delete
a test release afterwards with `gh release delete <tag> --cleanup-tag`.

The workflow refuses a version that is not `major.minor.patch` (plus an optional `-suffix`) or
that is already released. It
runs entirely on GitHub-hosted runners, from a clean checkout; each build job restores the
previous release's compiled dependencies from the Actions cache (GitHub drops a cache unused for
7 days, so a release after a longer gap builds everything again). On `windows-2025` one job runs
fmt, clippy and the tests while another builds the installer and the portable zip. It also builds
the Linux packages (`ubuntu-22.04`: AppImage, `.deb` and tarball, x86_64); untick **linux** when
starting the run to skip them. The checks run alongside the builds, not before them. Once the
checks passed and every enabled build succeeded it publishes release `v<version>` with all
packages, marked latest (Seiton's update check reads it). The version is stamped into the binary
at build time; the workspace `Cargo.toml` version is not used for releases.

The macOS `.dmg` (`macos-14`, Apple silicon) is experimental, unsigned (unless the signing secrets
below exist) and off by default: macOS is not supported yet and no CI compiles it. Tick **macos**
(`-f macos=true`) to include it. GitHub bills macOS minutes at 10x on a private repository, and
once ticked, a macOS job that fails or gets no runner blocks the whole release.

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

### Crash reports and symbols

A panic in any build appends a report to `crash.log` in the data folder (`app/src/crash.rs`):
the message with its `file:line`, the thread, the OS, a backtrace and an *anchor* (the runtime
address of `crash::install`). The next start shows "Seiton closed unexpectedly last time" with
Open crash log. Nothing is uploaded.

Release binaries ship without symbols, so the backtrace is raw addresses. Each release run
keeps the symbols as workflow artifacts (**Actions > the release run > Artifacts**,
`symbols-seiton-<version>-*`: `seiton.pdb`, `seiton.debug`, `seiton.dSYM.zip`); they are not
attached to the release. To symbolize, subtract `anchor` from an address, add the static
address of `crash::install` from the symbol file, and look that up (`addr2line -e seiton.debug`,
`atos -o seiton.dSYM/...`, or WinDbg/`llvm-symbolizer` with the `.pdb`). Symbol artifacts expire
after 30 days, and the installer artifacts after 1 day (the release keeps those), because
artifacts count against the account's 0.5 GB of Actions storage. Download the symbols for any
release you support for longer.

### Code signing

Unsigned installers make Windows SmartScreen warn ("Windows protected your PC"). The release
workflow signs `seiton.exe` (before it goes into the portable zip and the installer) and then
the setup exe, verifies both with `signtool verify /pa` and checks they carry an RFC 3161
timestamp, so they stay valid after the certificate expires. It picks the first method that
is configured:

1. **Azure Artifact Signing** (formerly Trusted Signing), when all six settings below exist.
2. **A certificate**, when `WINDOWS_CERT_PFX` or `WINDOWS_CERT_THUMBPRINT` exists.
3. **Nothing**: the release still succeeds, unsigned, with an "Unsigned release" warning on
   the run summary.

A half-configured Artifact Signing setup (some of the six settings missing) fails the release
instead of quietly shipping unsigned, and so does setting both `WINDOWS_CERT_PFX` and
`WINDOWS_CERT_THUMBPRINT`. Signing logic lives in `scripts/sign_windows.ps1`; the release runs
`scripts/sign_windows.tests.ps1` (plain `pwsh`, no Pester) first, which checks the choice of
method for every combination of settings. `signtool.exe` comes from the Windows SDK the runner
already has. Only timestamp server failures are retried (3 tries); any other signtool error
fails at once, so a hardware token is never hit with repeated attempts. The uninstaller Inno Setup
writes at install time (`unins000.exe`) is not signed; it is never downloaded, so SmartScreen
does not check it.

Settings are under **Settings > Secrets and variables > Actions** (or `gh secret set` /
`gh variable set`):

| Method | Name | Kind | Value |
| --- | --- | --- | --- |
| Artifact Signing | `AZURE_TENANT_ID` | secret | Directory (tenant) id of the app registration |
| Artifact Signing | `AZURE_CLIENT_ID` | secret | Application (client) id of the app registration |
| Artifact Signing | `AZURE_CLIENT_SECRET` | secret | A client secret of the app registration |
| Artifact Signing | `ARTIFACT_SIGNING_ENDPOINT` | variable | Region endpoint of the account, e.g. `https://weu.codesigning.azure.net/` |
| Artifact Signing | `ARTIFACT_SIGNING_ACCOUNT` | variable | Artifact Signing account name |
| Artifact Signing | `ARTIFACT_SIGNING_PROFILE` | variable | Certificate profile name |
| Certificate | `WINDOWS_CERT_PFX` | secret | The `.pfx` file, base64 (`[Convert]::ToBase64String([IO.File]::ReadAllBytes("cert.pfx"))`) |
| Certificate | `WINDOWS_CERT_PASSWORD` | secret | Its password |
| Certificate | `WINDOWS_CERT_THUMBPRINT` | variable | Instead of a PFX: SHA-1 thumbprint of a certificate in the runner's Windows certificate store. Hosted runners have none, so this only works if the Windows job moves to a machine holding the certificate |
| Certificate | `SIGN_TIMESTAMP_URL` | variable | Optional RFC 3161 server, default `http://timestamp.digicert.com` |
| Both | `SIGN_EXPECTED_SIGNER` | variable | Optional. The common name (CN) the signing certificate must have, e.g. the validated name. Without it, verification accepts any publicly trusted signer |

**Setting up Azure Artifact Signing** (Microsoft's managed signing; the certificate lives in
Microsoft's HSM and is renewed automatically):

1. In an Azure subscription, register the `Microsoft.CodeSigning` resource provider and create
   an **Artifact Signing account** (Basic SKU) in a supported region. The account's URI is
   `ARTIFACT_SIGNING_ENDPOINT`.
2. Give your own user the **Artifact Signing Identity Verifier** role on the account, then
   under **Identity validation** request a **Public** validation (organization or individual).
   Microsoft checks the identity; this can take from hours to a few days.
3. Create a **certificate profile** of type **Public Trust** on the validated identity. Its name
   is `ARTIFACT_SIGNING_PROFILE`.
4. In Microsoft Entra ID, create an **app registration** with a client secret, and give it the
   **Artifact Signing Certificate Profile Signer** role on the account (or the profile). Its
   tenant id, client id and secret are the three `AZURE_*` secrets.
5. Run a release and check the "Verify ... signature" steps; the setup exe's properties
   (Digital Signatures tab) should show the validated name.

Costs and eligibility (check Microsoft's current pages, this changes): the Basic SKU is about
USD 10 a month with a monthly signature quota far above what Seiton uses (two signatures per
release); Premium is not needed. Public identity validation has been limited to organizations
with a few years of verifiable history and individual developers in certain countries (at the
time of writing individuals only in the USA and Canada). If you are not eligible, use a
certificate instead.

**Using a certificate**: since 2023, publicly trusted code signing certificates (OV and EV)
must keep their private key on hardware, so CAs no longer hand out a `.pfx`. The release runs
on a GitHub-hosted runner, where no USB token can be plugged in, so such a certificate needs a
provider that signs remotely, or Artifact Signing instead.
`WINDOWS_CERT_PFX` is for certificates that do come as a file (older ones, or a
self-signed one for testing; a self-signed one fails the `/pa` verification step by design).
The script imports it from memory into the runner user's certificate store for the signing
and removes it, with its private key, afterwards; the PFX and its password never touch the
disk or signtool's command line.
Cheap options for open-source projects exist (for example Certum's open source code signing
certificate). Note that SmartScreen reputation builds up per certificate/identity over
downloads, so the first signed releases may still show a warning for a while.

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
Lint levels for the whole workspace are in `[workspace.lints]` in the root `Cargo.toml`; a new crate
opts in with `[lints] workspace = true`. A plain `cargo clippy` fails on clippy lints, and CI's
`-- -D warnings` also turns rustc warnings into errors.
To move to a newer Rust, bump `channel` in `rust-toolchain.toml` in its own pull request and fix
any new lints there.

Useful dev tools:

- `cargo run -p seiton-sync --example seed -- <dir>` fills a data folder from AniList search
  (`--bulk N` for performance runs).
- `cargo test -p seiton-torrent --test feeds_alive -- --ignored` checks the live torrent feeds.
- `cargo test -p seiton-player --test mpv_live -- --ignored` drives a real mpv.
- `scripts/torrent_clients_live.sh` checks the qBittorrent and Transmission APIs against real
  clients: it starts throwaway `qbittorrent-nox` and `transmission-daemon` instances on loopback
  (`sudo apt-get install -y qbittorrent-nox transmission-daemon`) and runs
  `cargo test -p seiton-torrent --test clients_live -- --ignored`. To use clients that are
  already running, set `SEITON_LIVE_QBITTORRENT=host:port` and/or
  `SEITON_LIVE_TRANSMISSION=host:port`, plus `..._USER` / `..._PASS`. A client without its
  variable is skipped. The test torrents are made up and have no peers; everything added is
  removed again.

### Checking dependencies

[cargo-deny](https://github.com/EmbarkStudios/cargo-deny) checks the dependencies in `Cargo.lock`
for the released platforms against `deny.toml`. Run it after changing dependencies; install it
from its release page or with `cargo install --locked cargo-deny`:

```sh
cargo deny --locked check --hide-inclusion-graph
```

- **advisories**: a known vulnerability, unsound or unmaintained crate (RustSec) fails. First try
  `cargo update -p <crate>`. Only when no compatible fixed version exists, add the advisory id
  with a reason to `ignore` in `deny.toml`. Yanked versions only warn.
- **licenses**: a licence outside the allow-list fails. Add one only if it is compatible with
  GPL-3.0-or-later.
- **sources**: only crates.io and the listed git repositories (the `zeronsh` gpui forks and two
  `zed-industries` crates those pull in), pinned to a `rev`.
- **bans**: duplicate versions of a crate only warn.

New advisories are published all the time, so this check can start failing without a change in
this repository.

## Installer

`installer/seiton.iss` is an Inno Setup 6 script: a per-user install into
`%LOCALAPPDATA%\Programs\Seiton` with Start menu shortcut (AppUserModelID `Seiton.Seiton`, used
by notifications). Build it locally with

```sh
cargo build --release -p seiton
iscc /DAppVersion=0.1.0 /DSourceDir=<folder with seiton.exe, LICENSE, THIRD_PARTY_NOTICES.md, README.md> /DOutputDir=dist installer\seiton.iss
```

## App icon

`assets/icon/seiton.svg` is the source of truth. The PNGs (`assets/icon/png/`), the multi-size
`seiton.ico` (exe via `app/build.rs`, installer, window) and the raw 32x32 `seiton-32.rgba`
(tray) are generated from it and committed. After editing the SVG, regenerate them with
resvg-py and Pillow from a virtual environment outside the repository:

```sh
uv venv ~/.cache/seiton-icon-venv
uv pip install --python ~/.cache/seiton-icon-venv resvg-py pillow
~/.cache/seiton-icon-venv/bin/python -I scripts/app_icon.py
```

## CI

CI (`.github/workflows/ci.yml`) runs on every pull request and every push to `main`, and can be
started by hand (**Actions > CI > Run workflow**). It has two jobs on GitHub-hosted runners:
`Linux (fmt, clippy, test)` on `ubuntu-latest` and `Windows (fmt, clippy, test)` on
`windows-2025`, the same image the Release workflow builds on. Both are required to merge into
`main`. The Linux job also runs `cargo deny` (see "Checking dependencies"), with a pinned
cargo-deny release checked against its sha256.

## PR reviews

Every non-draft pull request gets an automatic review from Claude Code
(`.github/workflows/claude-review.yml`), posted by `github-actions[bot]` as a GitHub review
(Files changed / Conversation tab). Its body is the summary: a verdict, merge risk, a promise
check and a fix prompt for coding agents. The findings are inline comments on the changed lines.
Every push gets a new review covering only the new commits. The verdict is text only: the bot
never approves or requests changes, so it never blocks a merge. Claude writes the review to a
file and a separate workflow step submits it. The reviewer is Claude Sonnet. The review method is
the `pr-review` skill in `.claude/skills/pr-review/SKILL.md` (change it with a PR like any other
code; agents working in this repo can use it too); the workflow adds the Seiton rules from
`AGENTS.md` on top. It may run fmt, clippy and tests to confirm a finding, but it is not a
substitute for the CI checks.

It runs on a self-hosted runner (Linux ARM64, label `seiton-review`) that the maintainer
runs, so it uses no Actions minutes:

- It calls the `claude` CLI that is installed and logged in on that machine, so no Claude secret
  is stored in GitHub. If reviews fail with an auth error, the maintainer logs in again there.
- Builds go to `~/seiton-target` on the runner (outside the checkout) and through sccache, so they
  stay incremental. After each review the workflow deletes that directory if it has grown past
  6 GB.
- PRs from forks are never reviewed, because the review builds the PR's code on the runner.
- Review jobs run one at a time; queued PRs wait for the runner.

To pause reviews, set the repository variable `CLAUDE_REVIEW` to `off`
(`gh variable set CLAUDE_REVIEW --body off`).

## Architecture and rules

Read `docs/ARCHITECTURE.md` first; product decisions are in `docs/FEATURES.md` ("Decisions"). In short:

- Pure logic in `seiton-core`/`seiton-parse`/`seiton-matching`; IO in the service crates;
  gpui only in `seiton-ui` and the app. OS-specific code only in `seiton-platform`.
- Offline-first: every edit goes through the store and the sync queue.
- The AniList token lives in the OS keyring, never on disk. Login uses Seiton's AniList client
  (id 56356, redirect URL `http://127.0.0.1:47653/callback`). Its secret is never committed:
  release builds get it from the `ANILIST_CLIENT_SECRET` repository secret through the
  `SEITON_ANILIST_CLIENT_SECRET` build-time variable and use the authorization code grant;
  builds without it use the implicit grant with the same client.
- UI: Zeron theme tokens from `seiton_ui::theme`; text sizes via
  `.text_size(ui_size(layout::TEXT_*))`, never `px()` for text.
- Keep UI render functions short: aim for at most about 100 lines (a soft limit, no lint checks
  it). Past 150 lines, split the function into one helper per section (`fn drawer_header(theme,
  d, cx)`), as in `app/src/pages/torrents/find.rs`. Long functions are hard to review, and every
  change to them conflicts.
- Budgets: cold start < 400 ms, < 120 MB RSS with 1000 entries, release exe < 30 MB
  (the release workflow fails above 30 MB). Last measured (2026-09, `seed --bulk 1000`):
  exe 16 MB; first frame 376-396 ms from `main` (~310 ms of it is gpui's D3D/DirectWrite
  init and window creation; `--debug` logs `startup:` stages); ~75 MB idle, ~105 MB after
  scrolling 501 cards. Linux builds with `opt-level = "s"` (release workflow): at 3 it was
  37 MB, mostly wgpu, naga and zbus, which Windows does not ship.
- After changing dependencies, regenerate `THIRD_PARTY_NOTICES.md` with
  `python scripts/crate_notices.py`.

## Reference sources

Seiton ports behaviour from these projects; clone them outside the repo when you need them.
The specs in `docs/specs/` and the code comments name the upstream source paths. Taiga's
`res/menu.xml` is missing from shallow clones; fetch the full history for it.

```sh
git clone --depth 1 https://github.com/erengy/taiga    # src/v1 = legacy app, src/gui = Qt rewrite
git clone --depth 1 https://github.com/zeronsh/zeron   # MIT; design reference only
git clone --depth 1 https://github.com/5rahim/seanime  # internal/library/{scanner,anime}, internal/util/comparison
git clone https://github.com/5rahim/habari && git -C habari checkout v0.1.12
```
