# Seiton

A lightweight, offline-first anime tracker for the desktop: [Taiga](https://github.com/erengy/taiga)'s
feature set with AniList as the only service, a frosted-dark UI built with
[GPUI](https://github.com/zeronsh/zui) in the style of [Zeron](https://github.com/zeronsh/zeron),
and title/episode matching ported from [Seanime](https://github.com/5rahim/seanime) and
[habari](https://github.com/5rahim/habari).

Written in Rust. Windows first, Linux supported, macOS later.

> Status: early development (milestone M0, the app shell and design system).

## Building

Requires a recent stable Rust (the GPUI fork needs 1.95 or newer). On Linux install the GPUI
system packages first:

```sh
sudo apt-get install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev \
  libx11-xcb-dev libxcb-xkb-dev libfontconfig-dev
cargo run -p seiton
```

## Documentation

- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md): crates, runtime model, offline behaviour
- [`docs/PLAN.md`](docs/PLAN.md): milestones
- [`docs/FEATURES.md`](docs/FEATURES.md): feature index with IDs
- [`docs/recon/`](docs/recon): source inventories of Taiga, Seanime and Zeron

## License

GPL-3.0-or-later, see [`LICENSE`](LICENSE). Third-party licences and attributions are listed in
[`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
