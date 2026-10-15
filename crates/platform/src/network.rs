//! OS network-change hint (DATA-09): tells the sync engine when the OS gains or loses internet
//! access, so it probes AniList at once instead of waiting out its backoff. Event driven, no
//! polling. Only a hint: the engine's probe decides whether Seiton is online.
//!
//! * Windows: `NotifyNetworkConnectivityHintChange` (iphlpapi, Windows 10 2004+), resolved at
//!   runtime so older builds still start; the callback runs on an OS thread-pool thread.
//! * Linux: NetworkManager's `StateChanged` signal on the system D-Bus, on its own thread.
//! * Elsewhere, or when the service is missing: nothing is ever sent and the channel closes.

/// What the OS reports. Repeats are filtered: only changes are sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetworkStatus {
    /// The OS reports internet access.
    Connected,
    /// The OS reports no network, or only local access.
    Disconnected,
}

/// Start watching for network changes. The current status arrives first where the OS
/// reports one; the channel closes when the hint is unavailable.
pub fn watch() -> async_channel::Receiver<NetworkStatus> {
    let (tx, rx) = async_channel::unbounded();
    imp::start(tx);
    rx
}

#[cfg(windows)]
mod imp {
    use super::NetworkStatus;
    use async_channel::Sender;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU8, Ordering};
    use windows_sys::Win32::Foundation::{BOOLEAN, HANDLE, NO_ERROR, WIN32_ERROR};
    use windows_sys::Win32::NetworkManagement::IpHelper::PNETWORK_CONNECTIVITY_HINT_CHANGE_CALLBACK;
    use windows_sys::Win32::Networking::WinSock::{
        NL_NETWORK_CONNECTIVITY_HINT, NL_NETWORK_CONNECTIVITY_LEVEL_HINT,
        NetworkConnectivityLevelHintConstrainedInternetAccess,
        NetworkConnectivityLevelHintInternetAccess, NetworkConnectivityLevelHintLocalAccess,
        NetworkConnectivityLevelHintNone,
    };
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };

    /// `NotifyNetworkConnectivityHintChange` (iphlpapi.h).
    type NotifyHintChange = unsafe extern "system" fn(
        PNETWORK_CONNECTIVITY_HINT_CHANGE_CALLBACK,
        *const c_void,
        BOOLEAN,
        *mut HANDLE,
    ) -> WIN32_ERROR;

    /// Handed to the callback; lives for the rest of the process.
    struct Context {
        tx: Sender<NetworkStatus>,
        /// Last status sent: 0 none yet, 1 connected, 2 disconnected.
        last: AtomicU8,
    }

    /// Map the OS connectivity level. Unknown and hidden levels say nothing.
    pub(super) fn status_from_level(
        level: NL_NETWORK_CONNECTIVITY_LEVEL_HINT,
    ) -> Option<NetworkStatus> {
        // `==` rather than `match`: matching on the windows-sys constants trips
        // `non_upper_case_globals` under `clippy -D warnings`.
        if level == NetworkConnectivityLevelHintInternetAccess
            || level == NetworkConnectivityLevelHintConstrainedInternetAccess
        {
            Some(NetworkStatus::Connected)
        } else if level == NetworkConnectivityLevelHintNone
            || level == NetworkConnectivityLevelHintLocalAccess
        {
            Some(NetworkStatus::Disconnected)
        } else {
            None
        }
    }

    pub(super) fn start(tx: Sender<NetworkStatus>) {
        let Some(notify) = resolve() else {
            tracing::debug!("network hint unavailable: no NotifyNetworkConnectivityHintChange");
            return;
        };
        let context = Box::into_raw(Box::new(Context {
            tx,
            last: AtomicU8::new(0),
        }));
        let mut handle: HANDLE = std::ptr::null_mut();
        // SAFETY: `notify` has the documented signature; the context stays valid for the life of
        // the process (never freed once registered) and `handle` is a valid out pointer.
        let err = unsafe { notify(Some(on_hint), context.cast_const().cast(), 1, &mut handle) };
        if err != NO_ERROR {
            // SAFETY: registration failed, so the OS holds no reference to the context.
            drop(unsafe { Box::from_raw(context) });
            tracing::debug!("network hint unavailable: error {err}");
        }
        // Registered for the life of the process: the handle is never cancelled.
    }

    /// Look the function up at runtime so Windows builds without it still start (no-op).
    fn resolve() -> Option<NotifyHintChange> {
        let dll: Vec<u16> = "iphlpapi.dll".encode_utf16().chain(Some(0)).collect();
        // SAFETY: a NUL-terminated wide string; loading is limited to System32.
        let module = unsafe {
            LoadLibraryExW(
                dll.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return None;
        }
        // SAFETY: a valid module handle and a NUL-terminated ANSI name.
        let proc = unsafe {
            GetProcAddress(
                module,
                c"NotifyNetworkConnectivityHintChange".as_ptr().cast(),
            )
        }?;
        // SAFETY: the export has the `NotifyHintChange` signature (iphlpapi.h).
        Some(unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, NotifyHintChange>(proc)
        })
    }

    /// Runs on an OS thread-pool thread for the initial status and every change.
    unsafe extern "system" fn on_hint(context: *const c_void, hint: NL_NETWORK_CONNECTIVITY_HINT) {
        // SAFETY: `context` is the `Context` leaked in `start`, valid for the process lifetime.
        let context = unsafe { &*context.cast::<Context>() };
        let Some(status) = status_from_level(hint.ConnectivityLevel) else {
            return;
        };
        let code = match status {
            NetworkStatus::Connected => 1,
            NetworkStatus::Disconnected => 2,
        };
        // Cost and roaming changes repeat the same level: send changes only.
        if context.last.swap(code, Ordering::Relaxed) != code {
            let _ = context.tx.try_send(status);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn levels_map_to_status() {
            assert_eq!(status_from_level(3), Some(NetworkStatus::Connected));
            assert_eq!(status_from_level(4), Some(NetworkStatus::Connected));
            assert_eq!(status_from_level(1), Some(NetworkStatus::Disconnected));
            assert_eq!(status_from_level(2), Some(NetworkStatus::Disconnected));
            assert_eq!(status_from_level(0), None);
            assert_eq!(status_from_level(5), None);
        }
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::NetworkStatus;
    use async_channel::Sender;

    /// Map NetworkManager's `NMState`. Unknown and transitional states say nothing.
    pub(super) fn status_from_nm_state(state: u32) -> Option<NetworkStatus> {
        match state {
            // NM_STATE_CONNECTED_GLOBAL
            70 => Some(NetworkStatus::Connected),
            // ASLEEP, DISCONNECTED, CONNECTED_LOCAL, CONNECTED_SITE
            10 | 20 | 50 | 60 => Some(NetworkStatus::Disconnected),
            // UNKNOWN, DISCONNECTING, CONNECTING
            _ => None,
        }
    }

    pub(super) fn start(tx: Sender<NetworkStatus>) {
        let spawned = std::thread::Builder::new()
            .name("seiton-network".into())
            .spawn(move || {
                if let Err(e) = watch_network_manager(&tx) {
                    tracing::debug!("network hint unavailable: {e}");
                }
            });
        if let Err(e) = spawned {
            tracing::debug!("network hint thread: {e}");
        }
    }

    /// Blocks on NetworkManager's signals until the receiver is dropped or the bus goes away.
    fn watch_network_manager(tx: &Sender<NetworkStatus>) -> zbus::Result<()> {
        let conn = zbus::blocking::Connection::system()?;
        let nm = zbus::blocking::Proxy::new(
            &conn,
            "org.freedesktop.NetworkManager",
            "/org/freedesktop/NetworkManager",
            "org.freedesktop.NetworkManager",
        )?;
        // Subscribe before reading the current state so no change falls in between.
        let changes = nm.receive_signal("StateChanged")?;
        let mut last = None;
        let mut forward = |state: u32| -> bool {
            let Some(status) = status_from_nm_state(state) else {
                return true;
            };
            if last == Some(status) {
                return true;
            }
            last = Some(status);
            tx.try_send(status).is_ok()
        };
        if !forward(nm.get_property::<u32>("State")?) {
            return Ok(());
        }
        for message in changes {
            let Ok(state) = message.body().deserialize::<u32>() else {
                continue;
            };
            if !forward(state) {
                break;
            }
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn nm_states_map_to_status() {
            assert_eq!(status_from_nm_state(70), Some(NetworkStatus::Connected));
            for s in [10, 20, 50, 60] {
                assert_eq!(status_from_nm_state(s), Some(NetworkStatus::Disconnected));
            }
            for s in [0, 30, 40] {
                assert_eq!(status_from_nm_state(s), None);
            }
        }
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::NetworkStatus;

    /// No hint on this platform yet: dropping the sender closes the channel.
    pub(super) fn start(_tx: async_channel::Sender<NetworkStatus>) {}
}
