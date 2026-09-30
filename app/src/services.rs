//! Startup wiring: data dir, logging, store, AniList client, sync engine, image cache
//! (ARCHITECTURE "Runtime model"). Everything here is created once in `main`.

use std::path::PathBuf;
use std::sync::Arc;

use seiton_anilist::{AccessToken, Client, ClientConfig, HttpConfig, ProxyConfig, ProxyKind};
use seiton_mapping::AniZipProvider;
use seiton_store::settings::{ProxyKind as StoreProxyKind, ProxySettings};
use seiton_store::{DataDirs, Settings, Store};
use seiton_sync::{HttpImages, ImageCache, SyncConfig, SyncEvent, SyncService, SystemClock};

/// Long-lived service handles (cheap to clone).
#[derive(Clone)]
pub struct Services {
    pub dirs: DataDirs,
    pub store: Store,
    pub sync: SyncService,
    pub images: ImageCache,
}

pub fn sync_config(settings: &Settings) -> SyncConfig {
    SyncConfig {
        sync_enabled: settings.account.sync_enabled,
        sync_at_startup: settings.account.sync_at_startup,
        username: settings.account.username.clone(),
        ttls: settings.cache.clone(),
        ..SyncConfig::default()
    }
}

pub fn proxy_config(p: &ProxySettings) -> ProxyConfig {
    let kind = match p.kind {
        StoreProxyKind::None => return ProxyConfig::System,
        StoreProxyKind::Http => ProxyKind::Http,
        StoreProxyKind::Socks5 => ProxyKind::Socks5,
    };
    if p.host.is_empty() {
        return ProxyConfig::System;
    }
    let opt = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    ProxyConfig::Custom {
        kind,
        host: p.host.clone(),
        port: p.port,
        username: opt(&p.username),
        password: opt(&p.password),
    }
}

/// Data directory: portable mode when a `portable` file sits next to the executable.
pub fn data_dirs() -> Result<DataDirs, String> {
    // `--data-dir <path>` (diagnostics, testing), else portable mode, else the per-OS dir.
    let mut args = std::env::args().skip_while(|a| a != "--data-dir");
    let explicit = args.nth(1).map(PathBuf::from);
    let portable = explicit.or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(PathBuf::from))
            .and_then(|dir| DataDirs::portable_override(&dir))
    });
    let dirs = DataDirs::resolve(portable.as_deref()).map_err(|e| e.to_string())?;
    dirs.ensure().map_err(|e| e.to_string())?;
    Ok(dirs)
}

/// Daily log file in the data dir (SHELL-05): warnings by default, debug with `--debug`.
/// The returned guard must live as long as the app.
pub fn init_logging(dirs: &DataDirs) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let debug = std::env::args().any(|a| a == "--debug");
    let filter = if debug {
        "debug,wgpu=warn,naga=warn"
    } else {
        "warn"
    };
    let appender = tracing_appender::rolling::daily(dirs.logs_dir(), "seiton.log");
    let (writer, guard) = tracing_appender::non_blocking(appender);
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::new(filter))
        .with_writer(writer)
        .with_ansi(false)
        .try_init()
        .ok()?;
    Some(guard)
}

/// Build everything and spawn the sync loop on the tokio runtime.
pub fn start(
    dirs: DataDirs,
    settings: &Settings,
    runtime: &tokio::runtime::Handle,
) -> Result<(Services, async_channel::Receiver<SyncEvent>), String> {
    let store = Store::open(dirs.db_path()).map_err(|e| e.to_string())?;
    let http_cfg = HttpConfig {
        proxy: proxy_config(&settings.proxy),
        ..HttpConfig::default()
    };
    let http = http_cfg.build_client().map_err(|e| e.to_string())?;
    let api = Client::new(ClientConfig {
        http: http_cfg,
        ..ClientConfig::default()
    })
    .map_err(|e| e.to_string())?;
    let mapping_base = if settings.mapping.base_url.trim().is_empty() {
        seiton_mapping::DEFAULT_BASE_URL.to_owned()
    } else {
        settings.mapping.base_url.clone()
    };
    let mapping = AniZipProvider::new(http.clone(), mapping_base);
    let clock = Arc::new(SystemClock);
    let (sync, events) = SyncService::new(
        store.clone(),
        Arc::new(api),
        Arc::new(mapping),
        clock.clone(),
        sync_config(settings),
    );
    let images = ImageCache::new(
        store.clone(),
        dirs.images_dir(),
        Arc::new(HttpImages(http)),
        clock,
        settings.cache.images_secs,
    );

    // The token lives in the OS credential store.
    match seiton_platform::secrets::load_token() {
        Ok(t) => sync.restore_session(t.map(|t| AccessToken {
            token: t.token,
            expires_at: t.expires_at,
        })),
        Err(e) => tracing::warn!("could not read the stored AniList token: {e}"),
    }

    let runner = sync.clone();
    runtime.spawn(async move { runner.run().await });
    Ok((
        Services {
            dirs,
            store,
            sync,
            images,
        },
        events,
    ))
}
