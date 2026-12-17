//! Linux tray icon via `org.kde.StatusNotifierItem` + `com.canonical.dbusmenu` over `zbus`
//! (SHELL-07, NP-14).
//!
//! No GTK or C tray libraries are needed: `zbus` is already in `seiton-platform`. A tray is
//! only considered active when a `org.kde.StatusNotifierWatcher` is on the session bus, has
//! accepted our item, and reports `IsStatusNotifierHostRegistered = true`. When no watcher or
//! host is present (stock GNOME, missing session bus) [`Tray::is_available`] is `false`, and
//! when the watcher or host disappears later [`TrayEvent::HostLost`] is sent so a hidden
//! window can be shown again.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender};
use std::time::Duration;

use async_channel::{Receiver, Sender};
use futures_util::StreamExt;
use zbus::names::{BusName, WellKnownName};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use super::{TrayBadge, TrayEvent, icon_rgba};

const START_TOOLTIP: &str = "Seiton";
const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_IFACE: &str = "org.kde.StatusNotifierWatcher";
const ITEM_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";

/// Cap initial D-Bus calls so a stalled watcher never blocks app startup.
const WATCHER_CALL_TIMEOUT: Duration = Duration::from_millis(500);
/// Cap waiting for the first host probe ([`Tray::wait_ready`]).
const STARTUP_WAIT: Duration = Duration::from_millis(1200);

const MENU_ROOT: i32 = 0;
const MENU_OPEN: i32 = 1;
const MENU_SETTINGS: i32 = 2;
const MENU_SEPARATOR: i32 = 3;
const MENU_EXIT: i32 = 4;

static ITEM_SEQ: AtomicU32 = AtomicU32::new(1);

/// ARGB32 network-byte-order pixmap entry `(width, height, bytes)`.
type IconPixmap = (i32, i32, Vec<u8>);
/// SNI tooltip tuple `(icon_name, icon_pixmap, title, description)`.
type ToolTip = (String, Vec<IconPixmap>, String, String);
/// DBusMenu layout node `(id, properties, children)`.
type MenuNode = (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>);

enum TrayCommand {
    SetTooltip(String),
    SetBadge(TrayBadge),
    Shutdown,
}

/// Pure host-availability transition, driving [`TrayEvent::HostLost`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HostTransition {
    Unchanged,
    BecameAvailable,
    Lost,
}

/// Tracks whether a live StatusNotifier host can currently display our icon and bring back a
/// hidden window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct HostTracker {
    available: bool,
}

impl HostTracker {
    pub(crate) fn is_available(self) -> bool {
        self.available
    }

    pub(crate) fn update(&mut self, next: bool) -> HostTransition {
        let prev = self.available;
        self.available = next;
        match (prev, next) {
            (false, true) => HostTransition::BecameAvailable,
            (true, false) => HostTransition::Lost,
            _ => HostTransition::Unchanged,
        }
    }
}

/// Whether the tray host is reachable and can display our item.
pub(crate) fn host_is_available(
    watcher_present: bool,
    item_registered: bool,
    host_registered: bool,
) -> bool {
    watcher_present && item_registered && host_registered
}

/// Unique well-known SNI bus name per item, as required by KDE and Ayatana watchers.
pub(crate) fn service_name(pid: u32, seq: u32) -> String {
    format!("org.kde.StatusNotifierItem-{pid}-{seq}")
}

/// Convert 32-bit `[R, G, B, A]` pixels to SNI `IconPixmap` ARGB32 network byte order
/// (`[A, R, G, B]` per pixel).
pub(crate) fn rgba_to_argb32(rgba: &[u8]) -> Vec<u8> {
    let mut argb = Vec::with_capacity(rgba.len());
    for &[r, g, b, a] in rgba.as_chunks::<4>().0 {
        argb.extend_from_slice(&[a, r, g, b]);
    }
    argb
}

/// Map a `com.canonical.dbusmenu` `Event` call to a [`TrayEvent`].
pub(crate) fn menu_event(id: i32, event_id: &str) -> Option<TrayEvent> {
    if event_id != "clicked" {
        return None;
    }
    match id {
        MENU_OPEN => Some(TrayEvent::Open),
        MENU_SETTINGS => Some(TrayEvent::Settings),
        MENU_EXIT => Some(TrayEvent::Exit),
        _ => None,
    }
}

fn str_val(s: &str) -> OwnedValue {
    Value::from(s)
        .try_to_owned()
        .expect("string converts to OwnedValue")
}

fn bool_val(b: bool) -> OwnedValue {
    OwnedValue::from(b)
}

fn filter_props(
    mut props: HashMap<String, OwnedValue>,
    property_names: &[String],
) -> HashMap<String, OwnedValue> {
    if !property_names.is_empty() {
        props.retain(|k, _| property_names.iter().any(|wanted| wanted == k));
    }
    props
}

/// Properties for one menu item, filtered by `property_names` (empty = all properties).
pub(crate) fn menu_item_props(
    id: i32,
    property_names: &[String],
) -> Option<HashMap<String, OwnedValue>> {
    let mut props = HashMap::new();
    match id {
        MENU_ROOT => {
            props.insert("children-display".into(), str_val("submenu"));
        }
        MENU_OPEN => {
            props.insert("type".into(), str_val("standard"));
            props.insert("label".into(), str_val("Open Seiton"));
            props.insert("enabled".into(), bool_val(true));
            props.insert("visible".into(), bool_val(true));
        }
        MENU_SETTINGS => {
            props.insert("type".into(), str_val("standard"));
            props.insert("label".into(), str_val("Settings"));
            props.insert("enabled".into(), bool_val(true));
            props.insert("visible".into(), bool_val(true));
        }
        MENU_SEPARATOR => {
            props.insert("type".into(), str_val("separator"));
            props.insert("visible".into(), bool_val(true));
        }
        MENU_EXIT => {
            props.insert("type".into(), str_val("standard"));
            props.insert("label".into(), str_val("Exit"));
            props.insert("enabled".into(), bool_val(true));
            props.insert("visible".into(), bool_val(true));
        }
        _ => return None,
    }
    Some(filter_props(props, property_names))
}

fn leaf_node_value(id: i32, property_names: &[String]) -> OwnedValue {
    let props = menu_item_props(id, property_names).unwrap_or_default();
    let node: MenuNode = (id, props, Vec::new());
    Value::from(node)
        .try_to_owned()
        .expect("menu node converts to OwnedValue")
}

/// Build the `com.canonical.dbusmenu` `GetLayout` tree for `parent_id`.
pub(crate) fn menu_layout(
    parent_id: i32,
    recursion_depth: i32,
    property_names: &[String],
) -> MenuNode {
    let props = menu_item_props(parent_id, property_names).unwrap_or_default();
    let children = if parent_id == MENU_ROOT && recursion_depth != 0 {
        [MENU_OPEN, MENU_SETTINGS, MENU_SEPARATOR, MENU_EXIT]
            .into_iter()
            .map(|id| leaf_node_value(id, property_names))
            .collect()
    } else {
        Vec::new()
    };
    (parent_id, props, children)
}

struct StatusNotifierItem {
    badge: TrayBadge,
    tooltip: String,
    events: Sender<TrayEvent>,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItem {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "seiton"
    }

    #[zbus(property)]
    fn title(&self) -> &str {
        "Seiton"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> u32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<IconPixmap> {
        vec![(32, 32, rgba_to_argb32(&icon_rgba(self.badge)))]
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<IconPixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<IconPixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_movie_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn tool_tip(&self) -> ToolTip {
        (
            String::new(),
            Vec::new(),
            self.tooltip.clone(),
            String::new(),
        )
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(MENU_PATH).expect("valid object path")
    }

    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.events.try_send(TrayEvent::Open);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {}

    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal)]
    async fn new_title(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_attention_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_overlay_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

struct DbusMenu {
    events: Sender<TrayEvent>,
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> (u32, MenuNode) {
        (1, menu_layout(parent_id, recursion_depth, &property_names))
    }

    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, HashMap<String, OwnedValue>)> {
        let ids: Vec<i32> = if ids.is_empty() {
            vec![
                MENU_ROOT,
                MENU_OPEN,
                MENU_SETTINGS,
                MENU_SEPARATOR,
                MENU_EXIT,
            ]
        } else {
            ids
        };
        ids.into_iter()
            .filter_map(|id| menu_item_props(id, &property_names).map(|p| (id, p)))
            .collect()
    }

    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
        let wanted = [name.clone()];
        menu_item_props(id, &wanted)
            .and_then(|mut p| p.remove(&name))
            .ok_or_else(|| zbus::fdo::Error::Failed(format!("unknown menu property {id}.{name}")))
    }

    fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        if let Some(ev) = menu_event(id, &event_id) {
            let _ = self.events.try_send(ev);
        }
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        let mut errors = Vec::new();
        for (id, event_id, _, _) in events {
            if menu_item_props(id, &[]).is_none() {
                errors.push(id);
            } else if let Some(ev) = menu_event(id, &event_id) {
                let _ = self.events.try_send(ev);
            }
        }
        errors
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal)]
    async fn items_properties_updated(
        emitter: &SignalEmitter<'_>,
        updated_props: Vec<(i32, HashMap<String, OwnedValue>)>,
        removed_props: Vec<(i32, Vec<String>)>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn item_activation_requested(
        emitter: &SignalEmitter<'_>,
        id: i32,
        timestamp: u32,
    ) -> zbus::Result<()>;
}

pub struct Tray {
    commands: Sender<TrayCommand>,
    host_available: Arc<AtomicBool>,
    /// One message after the first host probe; closed without one when there is no tray.
    ready: std::sync::mpsc::Receiver<()>,
    badge: TrayBadge,
    tooltip: String,
}

impl Tray {
    /// Starts the tray on its own thread and returns at once, so a slow session bus does not
    /// hold up startup. [`Self::is_available`] is `false` until the thread found a host, and
    /// stays so without a session bus.
    pub fn new() -> Result<(Tray, Receiver<TrayEvent>), String> {
        let (event_tx, event_rx) = async_channel::unbounded();
        let (cmd_tx, cmd_rx) = async_channel::unbounded();
        let host_available = Arc::new(AtomicBool::new(false));
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);

        let thread_avail = host_available.clone();
        std::thread::Builder::new()
            .name("seiton-tray".into())
            .spawn(move || run_tray_thread(event_tx, cmd_rx, thread_avail, ready_tx))
            .map_err(|e| format!("could not spawn tray thread: {e}"))?;

        Ok((
            Tray {
                commands: cmd_tx,
                host_available,
                ready: ready_rx,
                badge: TrayBadge::None,
                tooltip: START_TOOLTIP.to_owned(),
            },
            event_rx,
        ))
    }

    /// Wait until [`Self::is_available`] holds the result of the first host probe, at most
    /// [`STARTUP_WAIT`]. Blocks: only for a decision that cannot wait, like start minimized.
    pub fn wait_ready(&self) {
        if let Err(RecvTimeoutError::Timeout) = self.ready.recv_timeout(STARTUP_WAIT) {
            tracing::warn!("the first tray host probe timed out; the window stays visible");
        }
    }

    /// True only when a StatusNotifierWatcher and host are currently registered on the bus.
    pub fn is_available(&self) -> bool {
        self.host_available.load(Ordering::Acquire)
    }

    /// Tooltip text, e.g. "Watching: Frieren #14" (v1).
    pub fn set_tooltip(&mut self, text: &str) {
        if text != self.tooltip {
            self.tooltip = text.to_owned();
            let _ = self.commands.try_send(TrayCommand::SetTooltip(text.into()));
        }
    }

    pub fn set_badge(&mut self, badge: TrayBadge) {
        if badge != self.badge {
            self.badge = badge;
            let _ = self.commands.try_send(TrayCommand::SetBadge(badge));
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let _ = self.commands.try_send(TrayCommand::Shutdown);
    }
}

fn run_tray_thread(
    events: Sender<TrayEvent>,
    commands: Receiver<TrayCommand>,
    host_available: Arc<AtomicBool>,
    ready: SyncSender<()>,
) {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            tracing::info!("no tray: tray runtime: {e}");
            return;
        }
    };
    if let Err(e) = rt.block_on(run_tray_loop(events, commands, host_available, ready)) {
        tracing::info!("no tray: {e}");
    }
}

async fn probe_watcher(
    watcher: &zbus::Proxy<'_>,
    service: &str,
    registered: &mut bool,
    register_first: bool,
) -> bool {
    if register_first || !*registered {
        let reg = tokio::time::timeout(
            WATCHER_CALL_TIMEOUT,
            watcher.call_method("RegisterStatusNotifierItem", &(service,)),
        )
        .await;
        match reg {
            Ok(Ok(_)) => *registered = true,
            Ok(Err(e)) => {
                tracing::debug!("StatusNotifierWatcher.RegisterStatusNotifierItem failed: {e}");
                *registered = false;
                return false;
            }
            Err(_) => {
                tracing::debug!("StatusNotifierWatcher.RegisterStatusNotifierItem timed out");
                *registered = false;
                return false;
            }
        }
    }
    match tokio::time::timeout(
        WATCHER_CALL_TIMEOUT,
        watcher.get_property::<bool>("IsStatusNotifierHostRegistered"),
    )
    .await
    {
        Ok(Ok(host_reg)) => host_is_available(true, *registered, host_reg),
        Ok(Err(e)) => {
            tracing::debug!("IsStatusNotifierHostRegistered failed: {e}");
            false
        }
        Err(_) => {
            tracing::debug!("IsStatusNotifierHostRegistered timed out");
            false
        }
    }
}

async fn run_tray_loop(
    events: Sender<TrayEvent>,
    commands: Receiver<TrayCommand>,
    host_available: Arc<AtomicBool>,
    ready: SyncSender<()>,
) -> Result<(), String> {
    let conn = match zbus::Connection::session().await {
        Ok(c) => c,
        Err(e) => {
            return Err(format!("session D-Bus unavailable: {e}"));
        }
    };

    let item = StatusNotifierItem {
        badge: TrayBadge::None,
        tooltip: START_TOOLTIP.to_owned(),
        events: events.clone(),
    };
    let menu = DbusMenu {
        events: events.clone(),
    };
    if let Err(e) = conn.object_server().at(ITEM_PATH, item).await {
        return Err(format!("export StatusNotifierItem: {e}"));
    }
    if let Err(e) = conn.object_server().at(MENU_PATH, menu).await {
        return Err(format!("export DBusMenu: {e}"));
    }

    let seq = ITEM_SEQ.fetch_add(1, Ordering::Relaxed);
    let service = service_name(std::process::id(), seq);
    let well_known = match WellKnownName::try_from(service.as_str()) {
        Ok(name) => name,
        Err(e) => {
            return Err(format!("invalid tray bus name: {e}"));
        }
    };
    if let Err(e) = conn.request_name(well_known).await {
        return Err(format!("request tray bus name {service}: {e}"));
    }

    let dbus = match zbus::fdo::DBusProxy::new(&conn).await {
        Ok(p) => p,
        Err(e) => {
            return Err(format!("DBus proxy: {e}"));
        }
    };
    // Disable zbus's property cache: SNI watchers emit StatusNotifierHostRegistered /
    // StatusNotifierHostUnregistered instead of PropertiesChanged, so IsStatusNotifierHostRegistered
    // must always be read live (and without a noisy GetAll cache task on stock GNOME).
    let watcher = match zbus::proxy::Builder::<zbus::Proxy<'_>>::new(&conn)
        .destination(WATCHER_NAME)
        .and_then(|b| b.path(WATCHER_PATH))
        .and_then(|b| b.interface(WATCHER_IFACE))
        .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
    {
        Ok(builder) => match builder.build().await {
            Ok(p) => p,
            Err(e) => {
                return Err(format!("StatusNotifierWatcher proxy: {e}"));
            }
        },
        Err(e) => {
            return Err(format!("StatusNotifierWatcher proxy builder: {e}"));
        }
    };

    // Subscribe to watcher lifecycle signals before the initial probe so no transition is missed.
    let mut owner_changes = match dbus
        .receive_name_owner_changed_with_args(&[(0, WATCHER_NAME)])
        .await
    {
        Ok(s) => s,
        Err(e) => {
            return Err(format!("subscribe NameOwnerChanged: {e}"));
        }
    };
    let mut host_registered = match watcher.receive_signal("StatusNotifierHostRegistered").await {
        Ok(s) => s,
        Err(e) => {
            return Err(format!("subscribe StatusNotifierHostRegistered: {e}"));
        }
    };
    let mut host_unregistered = match watcher
        .receive_signal("StatusNotifierHostUnregistered")
        .await
    {
        Ok(s) => s,
        Err(e) => {
            return Err(format!("subscribe StatusNotifierHostUnregistered: {e}"));
        }
    };

    let mut tracker = HostTracker::default();
    let mut item_registered = false;
    let watcher_bus_name = BusName::from_static_str(WATCHER_NAME).expect("valid watcher bus name");
    let watcher_present = tokio::time::timeout(
        WATCHER_CALL_TIMEOUT,
        dbus.name_has_owner(watcher_bus_name.clone()),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or(false);

    if watcher_present {
        let avail = probe_watcher(&watcher, &service, &mut item_registered, true).await;
        tracker.update(avail);
        host_available.store(avail, Ordering::Release);
        tracing::info!(
            "Linux tray registered with StatusNotifierWatcher (host available: {avail})"
        );
    } else {
        tracing::info!(
            "no StatusNotifierWatcher on session bus; tray stays inactive until one appears"
        );
    }
    let _ = ready.send(());

    let item_ref = match conn
        .object_server()
        .interface::<_, StatusNotifierItem>(ITEM_PATH)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            // Nothing answers the icon any more, so nothing may hide into it.
            host_available.store(false, Ordering::Release);
            let _ = events.try_send(TrayEvent::HostLost);
            return Err(format!("StatusNotifierItem interface lookup: {e}"));
        }
    };

    let apply_availability = |next: bool, tracker: &mut HostTracker| {
        let transition = tracker.update(next);
        host_available.store(tracker.is_available(), Ordering::Release);
        match transition {
            HostTransition::Lost => {
                tracing::info!("StatusNotifier host disappeared; restoring hidden window if any");
                let _ = events.try_send(TrayEvent::HostLost);
            }
            HostTransition::BecameAvailable => {
                tracing::info!("StatusNotifier host became available");
            }
            HostTransition::Unchanged => {}
        }
    };

    loop {
        tokio::select! {
            cmd = commands.recv() => {
                match cmd {
                    Ok(TrayCommand::SetTooltip(text)) => {
                        let mut iface = item_ref.get_mut().await;
                        if iface.tooltip != text {
                            iface.tooltip = text;
                            let emitter = item_ref.signal_emitter();
                            let _ = StatusNotifierItem::new_tool_tip(emitter).await;
                            let _ = iface.tool_tip_changed(emitter).await;
                        }
                    }
                    Ok(TrayCommand::SetBadge(badge)) => {
                        let mut iface = item_ref.get_mut().await;
                        if iface.badge != badge {
                            iface.badge = badge;
                            let emitter = item_ref.signal_emitter();
                            let _ = StatusNotifierItem::new_icon(emitter).await;
                            let _ = iface.icon_pixmap_changed(emitter).await;
                        }
                    }
                    Ok(TrayCommand::Shutdown) | Err(_) => break,
                }
            }
            change = owner_changes.next() => {
                let Some(signal) = change else {
                    // Session bus disconnected.
                    apply_availability(false, &mut tracker);
                    break;
                };
                let Ok(args) = signal.args() else {
                    continue;
                };
                if args.new_owner().is_some() {
                    item_registered = false;
                    let avail = probe_watcher(&watcher, &service, &mut item_registered, true).await;
                    apply_availability(avail, &mut tracker);
                } else {
                    item_registered = false;
                    apply_availability(false, &mut tracker);
                }
            }
            sig = host_registered.next() => {
                if sig.is_none() {
                    apply_availability(false, &mut tracker);
                    break;
                }
                let avail = probe_watcher(&watcher, &service, &mut item_registered, false).await;
                apply_availability(avail, &mut tracker);
            }
            sig = host_unregistered.next() => {
                if sig.is_none() {
                    apply_availability(false, &mut tracker);
                    break;
                }
                let avail = if item_registered {
                    probe_watcher(&watcher, &service, &mut item_registered, false).await
                } else {
                    false
                };
                apply_availability(avail, &mut tracker);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgba_converts_to_argb32_network_order() {
        let rgba = [0x11, 0x22, 0x33, 0xff, 0xaa, 0xbb, 0xcc, 0x80];
        assert_eq!(
            rgba_to_argb32(&rgba),
            vec![0xff, 0x11, 0x22, 0x33, 0x80, 0xaa, 0xbb, 0xcc]
        );
        let icon = rgba_to_argb32(&icon_rgba(TrayBadge::Recognized));
        assert_eq!(icon.len(), 32 * 32 * 4);
        // Recognized green dot at (25, 25): RGBA [0x22, 0xc5, 0x5e, 0xff] -> ARGB [0xff, 0x22, 0xc5, 0x5e].
        let i = (25 * 32 + 25) * 4;
        assert_eq!(&icon[i..i + 4], &[0xff, 0x22, 0xc5, 0x5e]);
    }

    #[test]
    fn menu_events_map_clicked_items_only() {
        assert_eq!(menu_event(MENU_OPEN, "clicked"), Some(TrayEvent::Open));
        assert_eq!(
            menu_event(MENU_SETTINGS, "clicked"),
            Some(TrayEvent::Settings)
        );
        assert_eq!(menu_event(MENU_EXIT, "clicked"), Some(TrayEvent::Exit));
        assert_eq!(menu_event(MENU_SEPARATOR, "clicked"), None);
        assert_eq!(menu_event(MENU_ROOT, "clicked"), None);
        assert_eq!(menu_event(99, "clicked"), None);
        assert_eq!(menu_event(MENU_OPEN, "hovered"), None);
        assert_eq!(menu_event(MENU_OPEN, "opened"), None);
    }

    #[test]
    fn menu_layout_matches_windows_tray_items() {
        let (root_id, root_props, children) = menu_layout(MENU_ROOT, -1, &[]);
        assert_eq!(root_id, MENU_ROOT);
        assert_eq!(
            root_props
                .get("children-display")
                .and_then(|v| <&str>::try_from(v).ok()),
            Some("submenu")
        );
        assert_eq!(children.len(), 4);

        // Depth 0 returns root without children.
        let (_, _, shallow_children) = menu_layout(MENU_ROOT, 0, &[]);
        assert!(shallow_children.is_empty());

        // Property filtering keeps only requested keys.
        let filtered = menu_item_props(MENU_OPEN, &["label".into()]).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(
            filtered.get("label").and_then(|v| <&str>::try_from(v).ok()),
            Some("Open Seiton")
        );
        let sep = menu_item_props(MENU_SEPARATOR, &[]).unwrap();
        assert_eq!(
            sep.get("type").and_then(|v| <&str>::try_from(v).ok()),
            Some("separator")
        );
        assert!(menu_item_props(42, &[]).is_none());
    }

    #[test]
    fn host_availability_requires_watcher_registration_and_host() {
        assert!(!host_is_available(false, false, false));
        assert!(!host_is_available(true, false, true));
        assert!(!host_is_available(true, true, false));
        assert!(host_is_available(true, true, true));
    }

    #[test]
    fn host_tracker_emits_lost_only_when_dropping_from_available() {
        let mut t = HostTracker::default();
        assert!(!t.is_available());
        // Starting without a host is not a loss.
        assert_eq!(t.update(false), HostTransition::Unchanged);
        // Host arrives later.
        assert_eq!(t.update(true), HostTransition::BecameAvailable);
        assert!(t.is_available());
        // Repeated true is a no-op.
        assert_eq!(t.update(true), HostTransition::Unchanged);
        // Host disappears -> Lost so hidden windows are restored.
        assert_eq!(t.update(false), HostTransition::Lost);
        assert!(!t.is_available());
        // Second disappearance is a no-op.
        assert_eq!(t.update(false), HostTransition::Unchanged);
    }

    #[test]
    fn waiting_ends_early_when_the_tray_thread_gave_up() {
        let (ready_tx, ready) = std::sync::mpsc::sync_channel(1);
        let tray = Tray {
            commands: async_channel::unbounded().0,
            host_available: Arc::default(),
            ready,
            badge: TrayBadge::None,
            tooltip: String::new(),
        };
        drop(ready_tx);
        let start = std::time::Instant::now();
        tray.wait_ready();
        assert!(start.elapsed() < STARTUP_WAIT / 2);
        assert!(!tray.is_available());
    }

    #[test]
    fn service_name_follows_sni_convention() {
        assert_eq!(service_name(4077, 1), "org.kde.StatusNotifierItem-4077-1");
    }
}
