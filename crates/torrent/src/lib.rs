//! seiton-torrent: torrent feeds, Taiga's filter workflow, Seanime's auto-downloader and
//! BitTorrent client integration (spec: `docs/specs/TORRENTS.md`).

pub mod autodl;
pub mod clients;
pub mod download;
pub mod examine;
pub mod feed;
pub mod filter;
pub mod filter_io;
pub mod format;
pub mod lookup;
pub mod magnet;
pub mod model;
pub mod net;
pub mod notify;
pub mod repo;
pub mod search;
pub mod service;
pub mod settings;
pub mod util;
mod xml;
