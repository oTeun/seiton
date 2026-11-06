<div align="center">

<img src="assets/icon/png/seiton-128.png" width="96" alt="Seiton logo">

# Seiton

**A fast, offline-first anime tracker for the desktop, synced with AniList.**

[![Latest release](https://img.shields.io/github/v/release/oTeun/seiton?style=flat-square&label=release&color=6366f1)](https://github.com/oTeun/seiton/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/oTeun/seiton/total?style=flat-square&color=6366f1)](https://github.com/oTeun/seiton/releases)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue?style=flat-square)](LICENSE)
[![Rust 1.99](https://img.shields.io/badge/rust-1.99-orange?style=flat-square&logo=rust)](rust-toolchain.toml)
[![Platforms](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-lightgrey?style=flat-square)](#install)
[![Built with GPUI](https://img.shields.io/badge/UI-GPUI-black?style=flat-square)](https://github.com/zed-industries/zed/tree/main/crates/gpui)

[Download](https://github.com/oTeun/seiton/releases/latest) ·
[Features](#features) ·
[Build from source](#build-from-source) ·
[Contributing](CONTRIBUTING.md)

<br>

<img src="docs/screenshots/home.png" alt="Seiton home page with the next episode to watch and the Continue Watching row" width="880">

</div>

## Why Seiton

- **Offline first.** Your list lives in a local SQLite database. Every change works without a
  network and is queued, then synced to AniList when you are back online.
- **Native and light.** Written in Rust with a GPU-rendered UI. It starts in under half a second
  and stays light with a list of a thousand entries.
- **Knows what you watch.** Point it at your anime folders and play episodes in mpv. Seiton
  recognises the files, follows playback and updates your progress when an episode is done.

## Features

<table>
<tr>
<td width="50%" valign="top">

**Your list**
- Watching, Completed, Paused, Dropped and Planning pages
- Card and table views with filters, sorting and grouping
- Multi-select: the right-click menu edits every selected anime
- Scores, rewatches, start and finish dates, notes

**Discover**
- Home dashboard with the next episode to watch
- Airing schedule with countdowns
- Seasons browser and AniList search
- History and statistics

</td>
<td width="50%" valign="top">

**Library and playback**
- Scans your folders and matches files to anime
- Episode titles and stills, and what is on disk per episode
- Plays in mpv and updates progress after 85% (configurable)
- Now Playing page and tray status

**Torrents**
- RSS feeds with filters and automatic downloads
- Sends downloads to qBittorrent or Transmission
- Finds torrents for a single anime or episode

**And more:** light and dark themes with accent colours, native notifications, tray icon.

</td>
</tr>
</table>

<details>
<summary><b>More screenshots</b></summary>
<br>

**Anime page**: details, your list entry and the episodes on disk.

<img src="docs/screenshots/anime.png" alt="Anime page for Death Note" width="880">

**Anime list**: cards with progress, filter pills, sort and grouping.

<img src="docs/screenshots/list.png" alt="Anime list in the card view" width="880">

</details>

## Install

| Platform | Download |
|---|---|
| **Windows 10/11** (x64) | [Installer (`setup.exe`) or portable `.zip`](https://github.com/oTeun/seiton/releases/latest) |
| **Linux** | [Build from source](#build-from-source) |
| **macOS** | Planned |

For automatic progress updates, install [mpv](https://mpv.io/installation/) and set its path in
Settings > Playback if it is not on your `PATH`. To sync, sign in with AniList in
Settings > Account & Sync. Seiton works without an account too: your list is kept locally.

Torrent features are off until you choose a feed in Settings > Torrents. See
[Torrents and third-party sites](#torrents-and-third-party-sites).

## Build from source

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

AniList sign-in through the browser needs the client secret, which only official builds have.
Builds without it fall back to pasting a token by hand.

## Torrents and third-party sites

Seiton contains no torrent engine and hosts no content. It reads RSS feeds you choose and hands
what you pick to your own BitTorrent client. It contacts no torrent site until you choose a feed.
The feeds it offers to set up are run by third parties that Seiton does not control or endorse.
You are responsible for what you download and for following the law where you live.

Seiton is not affiliated with AniList or with any torrent site.

## Project layout

Seiton is a Cargo workspace: the app in [`app/`](app) and library crates under
[`crates/`](crates). The pure logic (model, filename parser, matcher) has no IO and no UI, so it
is tested headlessly.

| Document | What is in it |
|---|---|
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | Crates, runtime model, offline behaviour |
| [`docs/FEATURES.md`](docs/FEATURES.md) | Feature index with IDs and status |
| [`docs/PLAN.md`](docs/PLAN.md) | Milestones |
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
