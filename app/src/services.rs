//! Startup wiring: data dir, logging, store, AniList client, sync engine, image cache
//! (ARCHITECTURE "Runtime model"). Everything here is created once in `main`.

use std::path::PathBuf;
use std::sync::Arc;

use seiton_anilist::{AccessToken, Client, ClientConfig, HttpConfig, ProxyConfig, ProxyKind};
use seiton_mapping::AniZipProvider;
use seiton_platform::network::NetworkStatus;
use seiton_store::settings::{ProxyKind as StoreProxyKind, ProxySettings};
use seiton_store::{DataDirs, Settings, Store};
use seiton_sync::{
    HttpImages, ImageCache, NetworkHint, SyncConfig, SyncEvent, SyncService, SystemClock,
};

/// Long-lived service handles (cheap to clone).
#[derive(Clone)]
pub struct Services {
    pub dirs: DataDirs,
    pub store: Store,
    pub sync: SyncService,
    pub images: ImageCache,
    /// Torrent feeds, filters, automatic downloads and clients (TOR-*).
    pub torrents: seiton_torrent::TorrentService,
}

pub fn sync_config(settings: &Settings) -> SyncConfig {
    SyncConfig {
        sync_enabled: settings.account.sync_enabled,
        sync_at_startup: settings.account.sync_at_startup,
        username: settings.account.username.clone(),
        show_adult: settings.content.show_adult,
        ..SyncConfig::default()
    }
}

/// Keyring account of the proxy password (#249).
pub const PROXY_SECRET: &str = "proxy";

/// Fill in the proxy password from the OS keyring after loading the settings, moving one
/// that an older version left in settings.json (#249). Returns whether the settings file
/// has to be saved again, which drops the password from it.
pub fn restore_proxy_password(p: &mut ProxySettings) -> bool {
    use seiton_platform::secrets;
    restore_proxy_password_with(
        p,
        |pw| secrets::save_secret(PROXY_SECRET, pw),
        || secrets::load_secret(PROXY_SECRET),
    )
}

/// [`restore_proxy_password`] with the keyring passed in, for tests.
fn restore_proxy_password_with<E: std::fmt::Display>(
    p: &mut ProxySettings,
    save: impl FnOnce(&str) -> Result<(), E>,
    load: impl FnOnce() -> Result<Option<String>, E>,
) -> bool {
    if !p.legacy_password.is_empty() {
        // settings.json still has one, written by an older version: move it to the keyring.
        p.password = p.legacy_password.clone();
        match save(&p.password) {
            Ok(()) => {
                p.legacy_password.clear();
                true
            }
            Err(e) => {
                // Still used, and kept in the file until a later start can move it.
                tracing::warn!("could not move the proxy password to the keyring: {e}");
                false
            }
        }
    } else if p.username.is_empty() {
        // No username, so no password is used: leave the keyring alone.
        false
    } else {
        match load() {
            Ok(pw) => p.password = pw.unwrap_or_default(),
            Err(e) => tracing::warn!("could not read the proxy password: {e}"),
        }
        false
    }
}

/// The saved proxy; the system's when there is none, or when no client can be built with it
/// (a host or port that is not one). A wrong proxy must never keep Seiton from starting.
pub fn proxy_config(p: &ProxySettings) -> ProxyConfig {
    let kind = match p.kind {
        StoreProxyKind::None => return ProxyConfig::System,
        StoreProxyKind::Http => ProxyKind::Http,
        StoreProxyKind::Socks5 => ProxyKind::Socks5,
    };
    if p.host.is_empty() || p.port == 0 {
        return ProxyConfig::System;
    }
    let opt = |s: &str| (!s.is_empty()).then(|| s.to_owned());
    let proxy = ProxyConfig::Custom {
        kind,
        host: p.host.clone(),
        port: p.port,
        username: opt(&p.username),
        password: opt(&p.password),
    };
    if let Err(e) = proxy.check() {
        tracing::warn!("starting without the saved proxy: {e}");
        return ProxyConfig::System;
    }
    proxy
}

/// Single-instance endpoint for a data directory: one running Seiton per profile, so a
/// `--data-dir` profile (or a portable copy) runs beside the default one. FNV-1a keeps the
/// name stable across builds.
pub fn instance_name(root: &std::path::Path) -> String {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let key = root.to_string_lossy().to_lowercase();
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("seiton-{hash:016x}")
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
    let mut dirs = DataDirs::resolve(portable.as_deref()).map_err(|e| e.to_string())?;
    dirs.ensure().map_err(|e| e.to_string())?;
    // A PR test build works on its own copy of the data, so it can never migrate the
    // database the installed Seiton (or another test build) uses.
    if portable.is_none()
        && let Some(tag) = seiton_store::test_build_tag(env!("CARGO_PKG_VERSION"))
    {
        let test = dirs.test_build(&tag);
        test.seed_from(&dirs).map_err(|e| e.to_string())?;
        dirs = test;
    }
    Ok(dirs)
}

/// Log filter for the command line (SHELL-06): warnings by default, debug with `--debug`,
/// everything (trace) from Seiton's crates with `--verbose`.
pub fn log_filter(args: &[String]) -> &'static str {
    if args.iter().any(|a| a == "--verbose") {
        "debug,seiton=trace,seiton_sync=trace,seiton_player=trace,seiton_library=trace,\
         seiton_matching=trace,seiton_platform=trace,seiton_store=trace,seiton_anilist=trace,\
         wgpu=warn,naga=warn"
    } else if args.iter().any(|a| a == "--debug") {
        "debug,wgpu=warn,naga=warn"
    } else {
        "warn"
    }
}

/// Daily log file in the data dir (SHELL-05): see [`log_filter`] for `--debug`/`--verbose`.
/// The returned guard must live as long as the app.
pub fn init_logging(dirs: &DataDirs) -> Option<tracing_appender::non_blocking::WorkerGuard> {
    let filter = log_filter(&std::env::args().collect::<Vec<_>>());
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
/// Everything startup needs from disk, built on a worker thread while gpui initializes the
/// platform (D3D and DirectWrite take most of the cold start).
pub struct Prepared {
    pub services: Services,
    pub events: async_channel::Receiver<SyncEvent>,
    pub torrent_events: async_channel::Receiver<seiton_torrent::TorrentEvent>,
    pub list: seiton_store::Result<crate::state::ListSnapshot>,
}

/// Open the store, build the clients, restore the token and read the list. Nothing here
/// needs the async runtime; `spawn_sync` starts the engine once it exists.
pub fn prepare(dirs: DataDirs, settings: &Settings) -> Result<Prepared, String> {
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
    let feeds = Arc::new(seiton_torrent::ReqwestHttp(http.clone()));
    let images = ImageCache::new(
        store.clone(),
        dirs.images_dir(),
        Arc::new(HttpImages(http)),
        clock,
        seiton_store::CacheTtls::default().images_secs,
    );

    // The token lives in the OS credential store.
    match seiton_platform::secrets::load_token() {
        Ok(t) => sync.restore_session(t.map(|t| AccessToken {
            token: t.token,
            expires_at: t.expires_at,
        })),
        Err(e) => tracing::warn!("could not read the stored AniList token: {e}"),
    }

    let username = sync
        .viewer()
        .map_or_else(|| settings.account.username.clone(), |v| v.name);
    let (torrents, torrent_events) = seiton_torrent::TorrentService::new(
        store.clone(),
        feeds,
        Arc::new(seiton_torrent::ReqwestHttp::local()?),
        Arc::new(crate::torrent_service::AppLauncher),
        Arc::new(seiton_torrent::SystemClock),
        crate::torrent_service::service_config(
            dirs.root(),
            settings.app.title_language,
            settings.content.show_adult,
            &username,
        ),
    )
    .map_err(|e| e.to_string())?;
    // Before the proxy, which starts the built-in client.
    torrents.set_client_secrets(crate::torrent_service::load_secrets(&torrents.settings()));
    torrents.set_free_space(seiton_platform::disk::free_space);
    torrents.set_proxy(&settings.proxy);
    let mappings = sync.clone();
    torrents.set_mapping_fetch(Arc::new(move |id| {
        let sync = mappings.clone();
        Box::pin(async move {
            if let Err(e) = sync.mapping(id).await {
                tracing::debug!("torrent search: episode mapping: {e}");
            }
        })
    }));

    let list = crate::state::ListSnapshot::read(&store);
    Ok(Prepared {
        services: Services {
            dirs,
            store,
            sync,
            images,
            torrents,
        },
        events,
        torrent_events,
        list,
    })
}

/// Start the sync engine's background loop, fed by the OS network-change hint (DATA-09).
pub fn spawn_sync(services: &Services, runtime: &tokio::runtime::Handle) {
    let runner = services.sync.clone();
    runtime.spawn(async move { runner.run().await });
    // Event driven: the task sleeps on the channel. It ends when the hint is unavailable.
    let hints = seiton_platform::network::watch();
    let sync = services.sync.clone();
    runtime.spawn(async move {
        while let Ok(status) = hints.recv().await {
            sync.network_hint(match status {
                NetworkStatus::Connected => NetworkHint::Up,
                NetworkStatus::Disconnected => NetworkHint::Down,
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{instance_name, log_filter};
    use std::path::Path;

    // #429: a proxy that cannot be used never keeps Seiton from starting.
    #[test]
    fn an_unusable_proxy_is_left_out() {
        use super::{ProxyConfig, proxy_config};
        use seiton_store::settings::{ProxyKind, ProxySettings};
        let proxy = |host: &str, port| {
            proxy_config(&ProxySettings {
                kind: ProxyKind::Http,
                host: host.into(),
                port,
                ..Default::default()
            })
        };
        for good in ["127.0.0.1", "proxy.lan", "[::1]"] {
            assert!(matches!(proxy(good, 8080), ProxyConfig::Custom { .. }));
        }
        for (host, port) in [
            ("127.0.0.1:8080", 8080),
            ("127.0.0.1:8080", 0),
            ("proxy.lan", 0),
        ] {
            assert_eq!(proxy(host, port), ProxyConfig::System, "{host} {port}");
        }
    }

    // #249: where the proxy password comes from at startup.
    #[test]
    fn proxy_password_is_restored_from_the_keyring() {
        use super::restore_proxy_password_with;
        use seiton_store::settings::ProxySettings;
        use std::cell::RefCell;
        let proxy = |username: &str, legacy: &str| ProxySettings {
            username: username.into(),
            legacy_password: legacy.into(),
            ..Default::default()
        };
        let no_load = || -> Result<Option<String>, String> { panic!("keyring read") };
        let no_save = |_: &str| -> Result<(), String> { panic!("keyring write") };

        // An older settings.json still carries it: move it, then save the file without it.
        let saved = RefCell::new(None);
        let mut p = proxy("me", "hunter2");
        let save = |pw: &str| -> Result<(), String> {
            *saved.borrow_mut() = Some(pw.to_owned());
            Ok(())
        };
        assert!(restore_proxy_password_with(&mut p, save, no_load));
        assert_eq!(saved.borrow().as_deref(), Some("hunter2"));
        assert_eq!(
            (p.password.as_str(), p.legacy_password.as_str()),
            ("hunter2", "")
        );

        // No keyring: it is used, and stays in the file so a later save does not lose it.
        let mut p = proxy("me", "hunter2");
        let fail = |_: &str| -> Result<(), String> { Err("no secret service".into()) };
        assert!(!restore_proxy_password_with(&mut p, fail, no_load));
        assert_eq!(p.password, "hunter2");
        assert_eq!(p.legacy_password, "hunter2");

        // Moved already: read from the keyring.
        let mut p = proxy("me", "");
        let load = || -> Result<Option<String>, String> { Ok(Some("hunter2".into())) };
        assert!(!restore_proxy_password_with(&mut p, no_save, load));
        assert_eq!(p.password, "hunter2");
        // A keyring that cannot be read is not an error: no password this run.
        let mut p = proxy("me", "");
        let broken = || -> Result<Option<String>, String> { Err("locked".into()) };
        assert!(!restore_proxy_password_with(&mut p, no_save, broken));
        assert_eq!(p.password, "");

        // No username: the keyring is not asked at startup.
        let mut p = proxy("", "");
        assert!(!restore_proxy_password_with(&mut p, no_save, no_load));
    }

    #[test]
    fn instance_name_is_per_data_dir() {
        let a = instance_name(Path::new("/profiles/a"));
        assert_eq!(a, instance_name(Path::new("/profiles/a")));
        assert_ne!(a, instance_name(Path::new("/profiles/b")));
        assert!(a.starts_with("seiton-") && a.len() == 7 + 16);
    }

    #[test]
    fn verbose_and_debug_flags() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(log_filter(&args(&["seiton"])), "warn");
        assert!(log_filter(&args(&["seiton", "--debug"])).starts_with("debug,wgpu"));
        assert!(log_filter(&args(&["seiton", "--debug", "--verbose"])).contains("seiton=trace"));
    }
}
