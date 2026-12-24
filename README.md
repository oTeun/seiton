<div align="center">

### [⬇ Download for Windows & Linux](https://github.com/oTeun/seiton/releases/latest)

[![Latest release](https://img.shields.io/github/v/release/oTeun/seiton?style=flat-square&label=release&color=6366f1)](https://github.com/oTeun/seiton/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/oTeun/seiton/total?style=flat-square&color=6366f1)](https://github.com/oTeun/seiton/releases)
[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey?style=flat-square)](#install)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue?style=flat-square)](LICENSE)

[Features](#features) ·
[Screenshots](#screenshots) ·
[Install](#install) ·
[Contributing](CONTRIBUTING.md)

<br>

<img src="docs/screenshots/banner.png" alt="Seiton — Your anime list, always one click away. Offline-first desktop anime tracker with AniList sync and mpv detection." width="880">

<br>

Seiton keeps track of everything you watch. Press play and your progress updates itself, see at
a glance when the next episode airs, and keep your AniList in sync without opening a browser.

</div>

## Features

<table>
<tr>
<td width="50%" valign="top">

**AniList, Local-first**<br>
Your list lives on your computer. Everything works offline and **syncs to AniList** when you are back online.

</td>
<td width="50%" valign="top">

**Automatic downloads**<br>
Follow RSS feeds and new episodes go straight to your torrent client.

</td>
</tr>
<tr>
<td valign="top">

**Airing schedule**<br>
A weekly calendar with a countdown to every show you follow, and a notification when it airs.

</td>
<td valign="top">

**Knows what you watch**<br>
Detects what you play in mpv, updates your progress and remembers where you stopped.

</td>
</tr>
</table>

Plus card and table views, seasons, stats, light and dark themes and a tray icon. It opens in
under half a second, stays smooth with a thousand shows on your list, and is free and open
source: no ads, no tracking.

## Screenshots

<table>
<tr>
<td width="50%" valign="top">

**Anime page**: details, your list entry and the episodes on disk.

<img src="docs/screenshots/anime.png" alt="Anime page for Sousou no Frieren">

</td>
<td width="50%" valign="top">

**Anime list**: cards with progress, filters, sorting and grouping.

<img src="docs/screenshots/list.png" alt="Anime list in the card view">

</td>
</tr>
</table>

## Install

| Platform | Download |
|---|---|
| **Windows 10/11** (x64) | [Installer (`setup.exe`) or portable `.zip`](https://github.com/oTeun/seiton/releases/latest) |
| **Linux** (x86_64) | [AppImage, `.deb` or `.tar.gz`](https://github.com/oTeun/seiton/releases/latest), or [build from source](#build-from-source) |
| **macOS** | Not supported yet. Some releases may include an experimental, unsigned `.dmg` (Apple silicon) |

> **Windows SmartScreen:** releases are not code-signed yet, so Windows may show a SmartScreen warning on first run ("More info" > "Run anyway").

For automatic progress updates, install [mpv](https://mpv.io/installation/) — Seiton includes a
built-in setup helper (**Settings > Playback > Check setup…**) that detects mpv, checks its config,
and fixes common setup issues for you. Downloads need nothing else installed; to use qBittorrent
instead, choose it in **Settings > Torrents > Clients**, and the helper checks it too. To sync, sign
in with AniList in Settings > Account & Sync. Seiton works without an account too: your list is kept
locally.

Torrent features are off until you choose a feed in Settings > Torrents. See
[Torrents and third-party sites](#torrents-and-third-party-sites).

## Build from source

[![Rust 1.99](https://img.shields.io/badge/rust-1.99-orange?style=flat-square&logo=rust)](rust-toolchain.toml)
[![Built with GPUI](https://img.shields.io/badge/UI-GPUI-black?style=flat-square)](https://github.com/zed-industries/zed/tree/main/crates/gpui)

Seiton is written in Rust with a GPU-rendered UI ([GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)).
Your list lives in a local SQLite database; every change is queued and synced to AniList when a
network is available.

You need [rustup](https://rustup.rs). The Rust version is pinned in
[`rust-toolchain.toml`](rust-toolchain.toml) and installed automatically.

On Linux, install the GPUI system packages first (Debian/Ubuntu shown):

```sh
sudo apt-get install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev \
  libx11-xcb-dev libxcb-xkb-dev libfontconfig-dev
```

Then:

```sh
git clone https://github.com/oTeun/seiton
cd seiton
cargo run --release -p seiton
```

Source builds sign in with AniList through the browser using the implicit OAuth grant (official
builds embed the client secret for the authorization code grant). Pasting a token by hand also
works in both.

## Torrents and third-party sites

Seiton hosts no content. It reads RSS feeds you choose and downloads what you pick with its
built-in BitTorrent client, or hands it to qBittorrent, Transmission or another app. While the
built-in client downloads and seeds, others in the swarm can see your IP address, as with any
BitTorrent client. It contacts no torrent site until you choose a feed.
The feeds it offers to set up are run by third parties that Seiton does not control or endorse.
You are responsible for what you download and for following the law where you live.

Seiton is not affiliated with AniList or with any torrent site.

## AI disclosure

<a href="https://0rwx.com/" title="AI:X (Execute) on the 0rwx scale: AI made, human curated">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/badges/ai-x-white.png">
    <img src="assets/badges/ai-x-black.png" width="64" align="left" alt="AI:X, AI made (0rwx framework)">
  </picture>
</a>

Seiton is **AI:X** on the [0rwx](https://0rwx.com/) scale: most of its code is written by AI
coding agents, and a human decides what gets built, tests it and curates what is merged. Keep
this in mind when you rely on it, and please [report anything that looks wrong](https://github.com/oTeun/seiton/issues).

<br clear="left">

## Project layout

Seiton is a Cargo workspace: the app in [`app/`](app) and library crates under
[`crates/`](crates). The pure logic (model, filename parser, matcher) has no IO and no UI, so it
is tested headlessly.

| Document | What is in it |
|---|---|
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | Crates, runtime model, offline behaviour |
| [`docs/FEATURES.md`](docs/FEATURES.md) | Feature index with IDs and status |
| [`docs/PLAN.md`](docs/PLAN.md) | The original build plan (historical) |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | Workflow, checks, releases |

## Contributing

Issues and pull requests are welcome. Read [`CONTRIBUTING.md`](CONTRIBUTING.md) first: it
describes the GitHub flow, the checks a PR must pass (`cargo fmt`, `clippy -D warnings`,
`cargo test`) and the architecture rules.

## Acknowledgements

Seiton stands on the work of other open-source projects:

- [**Taiga**](https://github.com/erengy/taiga) by erengy: the feature set and the list and
  update-queue behaviour follow Taiga.
- [**Seanime**](https://github.com/5rahim/seanime) and [**habari**](https://github.com/5rahim/habari)
  by 5rahim: the filename parser and the matching logic are ported from them.
- [**Zeron**](https://github.com/zeronsh/zeron): the design system (tokens, motion, components),
  the Geist fonts and the Solar icons come from Zeron, and the GPUI fork from
  [zeronsh/zui](https://github.com/zeronsh/zui).
- [**AniList**](https://anilist.co) for the API and [**ani.zip**](https://api.ani.zip) for
  episode mappings.

Full licences and attributions are in [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).

## License

Seiton is licensed under [GPL-3.0-or-later](LICENSE).
