//! Download queue (14.7) and active API client transfers, plus the header's Downloads popover.

use std::time::Duration;

use gpui::{
    AnyElement, Context, Div, ElementId, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use seiton_torrent::download::DownloadState;
use seiton_torrent::service::TransferAction;
use seiton_ui::badge::notice_chip;
use seiton_ui::button::btn_ghost;
use seiton_ui::dialog::text_tooltip;
use seiton_ui::icons::{Icon, icon};
use seiton_ui::menu::popover_card;
use seiton_ui::theme::{Theme, hairline, ink, layout};
use seiton_ui::typography::ui_size;

use super::widgets::{
    POPOVER_OFFSET, caption, client_short, clock_time, countdown, float_top, list_card,
    section_head, state_pill,
};
use super::{PageEvent, TorConfirm, TorTab, TorrentsPage};
use crate::nav::Page;
use crate::pages::empty_state;
use crate::state::AppState;

/// Why a queued download is not being sent right now: no network, or a closed API client
/// that Seiton waits for or is starting (#285). Neither is an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueueWait {
    Network,
    Client { starting: bool },
}

fn queue_wait(
    d: &seiton_torrent::download::DownloadRequest,
    offline: bool,
    client: Option<&seiton_torrent::ClientWait>,
) -> Option<QueueWait> {
    if d.state != DownloadState::Queued {
        return None;
    }
    if offline {
        return Some(QueueWait::Network);
    }
    // A job retrying after a real error keeps its error and countdown.
    client
        .filter(|w| w.client == d.client && d.last_error.is_none())
        .map(|w| QueueWait::Client {
            starting: w.starting,
        })
}

/// Colour of a download's state pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PillTone {
    Plain,
    Accent,
    Success,
    Danger,
}

/// The state pill of a queue row (14.7, #285).
fn download_pill(
    state: DownloadState,
    wait: Option<QueueWait>,
    client: seiton_torrent::ClientKind,
) -> (String, PillTone) {
    let (text, tone) = match state {
        DownloadState::HandedOff => ("Sent", PillTone::Success),
        DownloadState::Done => ("Done", PillTone::Success),
        DownloadState::Failed => ("Failed", PillTone::Danger),
        DownloadState::Cancelled => ("Cancelled", PillTone::Plain),
        DownloadState::Held => ("On hold", PillTone::Plain),
        DownloadState::Queued => match wait {
            Some(QueueWait::Network) => ("Waiting for network", PillTone::Plain),
            Some(QueueWait::Client { starting }) => {
                let verb = if starting { "Starting" } else { "Waiting for" };
                return (format!("{verb} {}", client_short(client)), PillTone::Plain);
            }
            None => ("Queued", PillTone::Plain),
        },
        DownloadState::Fetching => ("Fetching", PillTone::Accent),
        DownloadState::Adding => ("Adding", PillTone::Accent),
        // #256: in the client, which is still fetching the file list for the selection.
        DownloadState::AwaitingFiles => ("Selecting files", PillTone::Accent),
    };
    (text.to_string(), tone)
}

/// "qBittorrent is not reachable · 3 waiting" (#285).
fn client_wait_text(w: &seiton_torrent::ClientWait) -> String {
    let name = client_short(w.client);
    if w.starting {
        return format!("Starting {name}\u{2026}");
    }
    format!("{name} is not reachable \u{b7} {} waiting", w.jobs)
}

/// Whether the Downloads tab has to ask this client for its transfers (15.4).
fn polls_transfers(client: seiton_torrent::ClientKind) -> bool {
    use seiton_torrent::ClientKind;
    matches!(client, ClientKind::QBittorrent | ClientKind::Transmission)
}

/// Who started a download, for the Downloads tab (8.11.4).
fn origin_label(o: seiton_torrent::download::DownloadOrigin) -> &'static str {
    use seiton_torrent::download::DownloadOrigin;
    match o {
        DownloadOrigin::FilterAuto => "Automatic",
        DownloadOrigin::Manual => "Feed",
        DownloadOrigin::Search => "Search",
        DownloadOrigin::Rule => "Rule",
    }
}

impl TorrentsPage {
    /// Probe the API client every minute while the feed is shown (toolbar status dot).
    pub(super) fn probe_client(&mut self, cx: &mut Context<Self>) {
        let now = AppState::now();
        let (kind, due) = {
            let t = &self.state.read(cx).torrent;
            (
                t.settings.download.client,
                !t.client_probe_running
                    && t.client_status
                        .as_ref()
                        .is_none_or(|(_, _, at)| now - at >= 60),
            )
        };
        if kind == seiton_torrent::ClientKind::External || !due {
            return;
        }
        self.state
            .update(cx, |s, _| s.torrent.client_probe_running = true);
        let svc = self.tor_svc(cx);
        let task = gpui_tokio::Tokio::spawn(cx, async move { svc.test_client(kind).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                let now = AppState::now();
                this.state.update(cx, |s, _| {
                    s.torrent.client_probe_running = false;
                    // #285: downloads waiting for the client go on now, not at the next
                    // slow check.
                    if matches!(r, Ok(Ok(_))) {
                        s.services.torrents.client_reachable(kind);
                    }
                    // The answer of a client that was switched away from says nothing.
                    if s.torrent.settings.download.client == kind {
                        s.torrent.client_status = Some(match r {
                            Ok(Ok(v)) => (true, v, now),
                            Ok(Err(e)) => (false, e, now),
                            Err(e) => (false, e.to_string(), now),
                        });
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Toolbar "Downloads" button with the client status dot and the queue popover (14.7).
    pub(super) fn downloads_popover_button(
        &mut self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const KEY: &str = "tor-dl-pop";
        let open = self.ui.open.as_deref() == Some(KEY);
        // The queue is only copied for the open popover, and only the rows it shows (#253);
        // the client wait only for it too, the on-hold count for the label (#285).
        let (client, status, downloads, client_wait, held) = {
            let t = &self.state.read(cx).torrent;
            let shown = if open { 8 } else { 0 };
            (
                t.settings.download.client,
                t.client_status.clone(),
                t.downloads.iter().take(shown).cloned().collect::<Vec<_>>(),
                t.client_wait.clone().filter(|_| open),
                t.held_downloads(),
            )
        };
        // The dot gets words too (UX.md 4.4): "qBittorrent · not running".
        let (dot, tip, word) = match (client, &status) {
            (seiton_torrent::ClientKind::External, _) => (
                ink(0.25),
                "Opens torrents in external app".to_string(),
                None,
            ),
            (_, Some((true, v, _))) => (
                theme.success,
                format!("{}: connected ({v})", client.label()),
                Some("connected"),
            ),
            (_, Some((false, e, _))) => (
                theme.danger,
                format!("{}: {e}", client.label()),
                Some("unreachable"),
            ),
            (_, None) => (
                ink(0.25),
                format!("{}: checking\u{2026}", client.label()),
                Some("checking"),
            ),
        };
        // A qBittorrent that does not answer gets the setup helper in the popover.
        let offer_setup = client == seiton_torrent::ClientKind::QBittorrent
            && matches!(status, Some((false, _, _)));
        // #285: downloads on hold matter more than the dot's word; the dot keeps the status.
        let label = if held > 0 {
            SharedString::from(format!("{} \u{b7} {held} on hold", client_short(client)))
        } else {
            match word {
                Some(w) => SharedString::from(format!("{} \u{b7} {w}", client_short(client))),
                None => SharedString::new_static(client_short(client)),
            }
        };
        let button = btn_ghost(theme, "")
            .id("tor-dl-btn")
            .when(!open, |el| el.tooltip(text_tooltip(tip)))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().size(px(7.0)).rounded_full().bg(dot))
                    .child(label),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                let t = &mut this.ui;
                t.open = if t.open.as_deref() == Some(KEY) {
                    None
                } else {
                    Some(KEY.to_string())
                };
                cx.notify();
            }));
        let mut el = div().relative().flex_none().child(button);
        if open {
            let now = AppState::now();
            let mut list = div().flex().flex_col();
            if downloads.is_empty() {
                list = list.child(
                    div()
                        .p(px(10.0))
                        .child(caption(theme, SharedString::new_static("No downloads"))),
                );
            }
            for d in downloads {
                list = list.child(self.download_row(theme, d, now, "pop", true, cx));
            }
            // #285: the closed client and "Start all" where the queue is looked at.
            let banner = client_wait.map(|w| {
                div().p(px(layout::SPACE_XS)).child(self.client_wait_banner(
                    theme,
                    &w,
                    "tor-dl-pop-start-client",
                    cx,
                ))
            });
            let start_all = (held > 0).then(|| {
                btn_ghost(theme, "Start all")
                    .id("tor-dl-pop-start-all")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.tor_svc(cx).start_held_downloads();
                    }))
            });
            let card = popover_card(theme)
                .id("tor-dl-pop-card")
                .w(px(460.0))
                .max_h(px(420.0))
                .overflow_y_scroll()
                .children(banner)
                .child(list)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_end()
                        .gap(px(layout::SPACE_XS))
                        .p(px(6.0))
                        .when(offer_setup, |el| {
                            el.child(
                                btn_ghost(theme, SharedString::new_static("Fix qBittorrent…"))
                                    .id("tor-dl-pop-setup")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.ui.open = None;
                                        cx.emit(PageEvent::OpenSetupHelper(
                                            crate::setup_helper::Tool::QBittorrent,
                                        ));
                                    })),
                            )
                        })
                        .children(start_all)
                        .child(
                            btn_ghost(theme, SharedString::new_static("All downloads"))
                                .id("tor-dl-pop-all")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.ui.open = None;
                                    this.ui.tab = TorTab::Downloads;
                                    cx.notify();
                                })),
                        ),
                );
            el = el.child(float_top(
                "tor-dl-pop-float",
                div().child(card),
                POPOVER_OFFSET,
                cx,
            ));
        }
        el.into_any_element()
    }

    /// Download feed rows (Enter, the row button, double-click, the row menu).
    pub(super) fn download_feed(&mut self, keys: &[String], cx: &mut Context<Self>) {
        self.tor_svc(cx).download(keys);
        self.flash_held(keys.len(), cx);
    }

    /// When the queue starts on a button (#285), say where the new downloads went.
    pub(super) fn flash_held(&mut self, n: usize, cx: &mut Context<Self>) {
        if n > 0 && self.tor_svc(cx).queue_held() {
            self.state.update(cx, |s, _| {
                s.flash(crate::torrent_service::queued_text(n, true), false)
            });
        }
    }

    /// "Start qBittorrent" (#285), or the way to Settings > Torrents > Clients when Seiton does
    /// not know where the client is.
    pub(super) fn start_client_button(
        &mut self,
        theme: &Theme,
        id: impl Into<ElementId>,
        kind: seiton_torrent::ClientKind,
        can_start: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if can_start {
            btn_ghost(theme, format!("Start {}", client_short(kind)))
                .id(id)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |s, _| {
                        s.start_torrent_client(kind);
                    });
                    cx.notify();
                }))
                .into_any_element()
        } else {
            btn_ghost(theme, format!("Set up {}", client_short(kind)))
                .id(id)
                .tooltip(text_tooltip(format!(
                    "{} not found \u{2014} set executable in Settings",
                    kind.label()
                )))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.ui.open = None;
                    cx.emit(PageEvent::OpenTorrentSettings(
                        crate::pages::settings::TorrentTab::Clients,
                    ));
                }))
                .into_any_element()
        }
    }

    /// "qBittorrent is not running · 3 downloads wait" with its Start button (#285), on top
    /// of Torrents > Downloads and in the Downloads popover.
    fn client_wait_banner(
        &mut self,
        theme: &Theme,
        w: &seiton_torrent::ClientWait,
        id: &'static str,
        cx: &mut Context<Self>,
    ) -> Div {
        let start =
            (!w.starting).then(|| self.start_client_button(theme, id, w.client, w.can_start, cx));
        let hint = if w.starting {
            "Resumes once the client responds."
        } else if w.client == seiton_torrent::ClientKind::QBittorrent {
            "Resumes automatically once qBittorrent is running with Web UI enabled."
        } else {
            "Resumes automatically once running."
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::SPACE_SM))
            .px(px(layout::SPACE_MD))
            .py(px(layout::SPACE_SM))
            .rounded(px(layout::CARD_RADIUS))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_card)
            .child(
                icon(if w.starting {
                    Icon::Download
                } else {
                    Icon::Warning
                })
                .flex_none()
                .size(px(14.0))
                .text_color(if w.starting {
                    theme.accent
                } else {
                    theme.warning
                }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child(SharedString::from(client_wait_text(w))),
                    )
                    .child(caption(theme, hint)),
            )
            .children(start)
    }

    /// One queue row (Downloads tab and toolbar popover).
    fn download_row(
        &mut self,
        theme: &Theme,
        d: seiton_torrent::download::DownloadRequest,
        now: i64,
        prefix: &str,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = d.id;
        let (offline, wait, can_start) = {
            let s = self.state.read(cx);
            let offline = s.connectivity == seiton_sync::Connectivity::Offline;
            let w = s.torrent.client_wait.as_ref();
            (
                offline,
                queue_wait(&d, offline, w),
                w.is_some_and(|w| w.can_start),
            )
        };
        // Offline or a closed client is a normal state: queued downloads wait, no retry
        // countdown and no "Retry now" (redesign, #285).
        let waiting = wait.is_some();
        let (pill, tone) = download_pill(d.state, wait, d.client);
        let state_badge = state_pill(
            theme,
            pill,
            match tone {
                PillTone::Plain => None,
                PillTone::Accent => Some(theme.accent),
                PillTone::Success => Some(theme.success),
                PillTone::Danger => Some(theme.danger),
            },
        );
        let mut details = vec![format!(
            "{} · {}",
            origin_label(d.origin),
            client_short(d.client)
        )];
        if d.attempts > 1 {
            details.push(format!("{} attempts", d.attempts));
        }
        let retrying = d.state == DownloadState::Queued && !waiting;
        if let Some(at) = d.next_attempt_at.filter(|at| *at > now && retrying) {
            details.push(format!("retry in {}", countdown(at - now)));
        }
        if let Some(dest) = d.destination.as_ref().filter(|_| !compact) {
            details.push(dest.display().to_string());
        }
        let folder = d.destination.clone().or_else(|| {
            d.torrent_file
                .as_ref()
                .and_then(|p| p.parent().map(Into::into))
        });
        let eid = |what: &str| ElementId::from(SharedString::from(format!("{prefix}-{what}-{id}")));
        let mut actions = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .flex_none();
        let client_wait = matches!(wait, Some(QueueWait::Client { .. }));
        if matches!(d.state, DownloadState::Failed | DownloadState::Cancelled)
            || (d.state == DownloadState::Queued && d.next_attempt_at.is_some() && !client_wait)
        {
            actions = actions.child(btn_ghost(theme, "Retry").id(eid("retry")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).retry_download(id);
                }),
            ));
        }
        // #285: held downloads wait for Start; queued ones can be put on hold.
        // In the compact popover, the banner above already has Start client, and "Open folder"
        // would squeeze out the title and clip the state pill (#348).
        if d.state == DownloadState::Held {
            actions = actions.child(btn_ghost(theme, "Start").id(eid("start")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).start_download(id);
                }),
            ));
        } else if !compact && wait == Some(QueueWait::Client { starting: false }) {
            let start =
                self.start_client_button(theme, eid("start-client"), d.client, can_start, cx);
            actions = actions.child(start);
        } else if d.state == DownloadState::Queued && !client_wait {
            actions = actions.child(btn_ghost(theme, "Hold").id(eid("hold")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).hold_download(id);
                }),
            ));
        }
        if d.state.is_active() && d.state != DownloadState::Held {
            actions = actions.child(btn_ghost(theme, "Cancel").id(eid("cancel")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).cancel_download(id);
                }),
            ));
        } else {
            actions = actions.child(btn_ghost(theme, "Remove").id(eid("remove")).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.tor_svc(cx).remove_download(id);
                }),
            ));
        }
        if !compact && let Some(f) = folder.filter(|f| f.is_dir()) {
            actions = actions.child(btn_ghost(theme, "Open folder").id(eid("open")).on_click(
                cx.listener(move |_, _, _, _| {
                    let _ = seiton_platform::shell::open_path(&f);
                }),
            ));
        }
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.0))
            .px(px(if compact { 10.0 } else { 16.0 }))
            .py(px(if compact { 8.0 } else { 12.0 }))
            .border_b_1()
            .border_color(hairline(0.05))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(div().truncate().child(SharedString::from(d.title.clone())))
                    .child(caption(theme, details.join(" · ")).truncate())
                    .children(
                        d.last_error
                            .clone()
                            .filter(|_| d.state == DownloadState::Failed || !offline)
                            .map(|e| {
                                div()
                                    .text_size(ui_size(layout::TEXT_SMALL))
                                    .text_color(theme.danger)
                                    .child(SharedString::from(e))
                            }),
                    ),
            )
            .child(actions)
            .child(state_badge)
    }

    pub(super) fn downloads_tab(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Div {
        let (downloads, client, offline, client_wait) = {
            let s = self.state.read(cx);
            (
                s.torrent.downloads.clone(),
                s.torrent.settings.download.client,
                s.connectivity == seiton_sync::Connectivity::Offline,
                s.torrent.client_wait.clone(),
            )
        };
        let now = AppState::now();
        let transfers = self.transfers_sections(theme, cx);
        let waiting = self.waiting_section(theme, now, cx);
        if downloads.is_empty() && waiting.is_none() {
            return div()
                .flex()
                .flex_col()
                .gap(px(24.0))
                .child(empty_state(theme, Icon::Download, "No downloads", ""))
                .children(transfers);
        }
        // #285: the closed client first, it holds the whole queue back.
        let banner = client_wait.map(|w| self.client_wait_banner(theme, &w, "dl-start-client", cx));
        let (held, downloads): (Vec<_>, Vec<_>) = downloads
            .into_iter()
            .partition(|d| d.state == DownloadState::Held);
        let (active, done): (Vec<_>, Vec<_>) =
            downloads.into_iter().partition(|d| d.state.is_active());
        let finished: Vec<i64> = done.iter().map(|d| d.id).collect();
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(28.0))
            .children(banner)
            .children(waiting);
        if !held.is_empty() {
            let count = held.len();
            let mut list = list_card(theme);
            for d in held {
                list = list.child(self.download_row(theme, d, now, "dl", false, cx));
            }
            let start_all = btn_ghost(theme, "Start all")
                .id("dl-start-all")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.tor_svc(cx).start_held_downloads();
                }));
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(section_head(
                        theme,
                        &format!("On hold ({count})"),
                        Some(start_all.into_any_element()),
                    ))
                    .child(list),
            );
        }
        if !active.is_empty() {
            let mut list = list_card(theme);
            for d in active {
                list = list.child(self.download_row(theme, d, now, "dl", false, cx));
            }
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(section_head(
                        theme,
                        &format!("Sending to {}", client_short(client)),
                        offline.then(|| caption(theme, "Offline").into_any_element()),
                    ))
                    .child(list),
            );
        }
        out = out.children(transfers);
        if !done.is_empty() {
            let mut list = list_card(theme);
            for d in done {
                list = list.child(self.download_row(theme, d, now, "dl", false, cx));
            }
            let remove = btn_ghost(theme, "Clear")
                .id("dl-remove-finished")
                .on_click(cx.listener(move |this, _, _, cx| {
                    let svc = this.tor_svc(cx);
                    for id in &finished {
                        svc.remove_download(*id);
                    }
                }));
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(section_head(theme, "Sent", Some(remove.into_any_element())))
                    .child(list),
            );
        }
        out
    }

    /// "Waiting for a better release" (8.11.2): the best release so far of each episode, with
    /// Download now and Skip. `None` when nothing waits.
    fn waiting_section(&mut self, theme: &Theme, now: i64, cx: &mut Context<Self>) -> Option<Div> {
        let (waiting, lookup) = self
            .state
            .update(cx, |s, _| (s.torrent.waiting.clone(), s.torrent_lookup()));
        if waiting.is_empty() {
            return None;
        }
        // Until the anime views are read the releases' own titles show.
        let lookup = lookup.unwrap_or_default();
        let mut list = list_card(theme);
        for w in waiting {
            let id = w.id;
            let eid = |what: &str| ElementId::from(SharedString::from(format!("wait-{what}-{id}")));
            let title = seiton_torrent::automatic::episode_title(&w.item, lookup.as_ref());
            let mut details = vec![format!("Best so far: {}", w.item.item.title)];
            if let Some(n) = w.item.item.seeders {
                details.push(if n == 1 {
                    "1 seed".to_string()
                } else {
                    format!("{n} seeds")
                });
            }
            let actions = div()
                .flex()
                .flex_row()
                .gap(px(layout::SPACE_XS))
                .flex_none()
                .child(
                    btn_ghost(theme, "Download now")
                        .id(eid("now"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tor_svc(cx).download_waiting_now(id);
                            this.flash_held(1, cx);
                        })),
                )
                .child(
                    btn_ghost(theme, "Skip")
                        .id(eid("skip"))
                        .tooltip(text_tooltip("Archive as skipped"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tor_svc(cx).skip_waiting(id);
                        })),
                );
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::SPACE_MD))
                    .px(px(layout::SPACE_LG))
                    .py(px(layout::SPACE_MD))
                    .border_b_1()
                    .border_color(hairline(0.05))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(1.0))
                            .child(div().truncate().child(SharedString::from(title)))
                            .child(caption(theme, details.join(" · ")).truncate()),
                    )
                    .child(actions)
                    .child(state_pill(
                        theme,
                        format!("Until {}", clock_time(w.due_at, now)),
                        Some(theme.accent),
                    )),
            );
        }
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(section_head(theme, "Waiting for a better release", None))
                .child(list),
        )
    }

    /// Poll the selected client's transfers every 5 s while the Downloads tab is visible (15.4).
    /// Not for an external application, which has none, nor the built-in client, which sends its
    /// own.
    fn poll_transfers(&mut self, cx: &mut Context<Self>) {
        if self.ui.transfers_polling {
            return;
        }
        self.ui.transfers_polling = true;
        cx.spawn(async move |this, cx| {
            loop {
                let started = this.update(cx, |this, cx| {
                    let client = this.state.read(cx).torrent.settings.download.client;
                    if !polls_transfers(client) {
                        this.ui.transfers_polling = false;
                        return None;
                    }
                    let svc = this.tor_svc(cx);
                    let task =
                        gpui_tokio::Tokio::spawn(cx, async move { svc.transfers(client).await });
                    Some((client, task))
                });
                let Ok(Some((client, task))) = started else {
                    return;
                };
                let r = task.await;
                let visible = this.update(cx, |this, cx| {
                    this.state.update(cx, |s, _| {
                        if s.torrent.settings.download.client != client {
                            return; // Another client was selected meanwhile.
                        }
                        s.torrent.transfers = match r {
                            Ok(Ok(Some(list))) => Some(Ok(list)),
                            Ok(Ok(None)) => None,
                            Ok(Err(e)) => Some(Err(e)),
                            Err(e) => Some(Err(e.to_string())),
                        };
                    });
                    cx.notify();
                    let visible = this.ui.tab == TorTab::Downloads
                        && this.state.read(cx).page() == Page::Torrents;
                    if !visible {
                        this.ui.transfers_polling = false;
                    }
                    visible
                });
                if !matches!(visible, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(5)).await;
            }
        })
        .detach();
    }

    /// What the selected client is doing (15.4), then what the built-in client still does after
    /// another one was selected.
    fn transfers_sections(&mut self, theme: &Theme, cx: &mut Context<Self>) -> Vec<Div> {
        use seiton_torrent::ClientKind::Builtin;
        let (client, transfers, builtin) = {
            let t = &self.state.read(cx).torrent;
            (
                t.settings.download.client,
                t.transfers.clone(),
                t.builtin_transfers.clone(),
            )
        };
        let mut out = Vec::new();
        if polls_transfers(client) {
            self.poll_transfers(cx);
            let title = format!("In {}", client_short(client));
            out.push(self.transfers_section(theme, client, &title, transfers, cx));
        }
        if client == Builtin {
            out.push(self.transfers_section(theme, Builtin, "Transfers", Some(Ok(builtin)), cx));
        } else if !builtin.is_empty() {
            let title = client_short(Builtin);
            out.push(self.transfers_section(theme, Builtin, title, Some(Ok(builtin)), cx));
        }
        out
    }

    fn transfers_section(
        &mut self,
        theme: &Theme,
        client: seiton_torrent::ClientKind,
        title: &str,
        transfers: Option<Result<Vec<seiton_torrent::clients::ClientTorrent>, String>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut list = list_card(theme);
        match transfers {
            None => {
                list = list.child(
                    div()
                        .p(px(12.0))
                        .child(caption(theme, SharedString::new_static("Loading\u{2026}"))),
                )
            }
            Some(Err(e)) => list = list.child(div().p(px(12.0)).child(notice_chip(theme, true, e))),
            Some(Ok(v)) if v.is_empty() => {
                list = list.child(div().p(px(12.0)).child(caption(
                    theme,
                    SharedString::new_static("No active transfers."),
                )))
            }
            Some(Ok(v)) => {
                use seiton_torrent::clients::TorrentStatus;
                for (i, t) in v.into_iter().enumerate() {
                    let paused = matches!(t.status, TorrentStatus::Paused | TorrentStatus::Stopped)
                        || t.error.is_some();
                    let status = match t.status {
                        TorrentStatus::Downloading => {
                            state_pill(theme, "Downloading", Some(theme.accent))
                        }
                        TorrentStatus::Seeding => state_pill(theme, "Seeding", Some(theme.success)),
                        TorrentStatus::Paused => state_pill(theme, "Paused", None),
                        TorrentStatus::Stopped => state_pill(theme, "Stopped", None),
                        TorrentStatus::Other if t.error.is_some() => {
                            state_pill(theme, "Error", Some(theme.danger))
                        }
                        TorrentStatus::Other => state_pill(theme, "Other", None),
                    };
                    let progress = t.progress.clamp(0.0, 1.0) as f32;
                    let bar_color = match t.status {
                        TorrentStatus::Seeding => theme.success,
                        TorrentStatus::Downloading => theme.accent,
                        _ => theme.text_faint,
                    };
                    let speed = |b: u64| format!("{}/s", seiton_torrent::util::format_size(b));
                    let mut details = vec![
                        format!("{:.1}%", t.progress * 100.0),
                        seiton_torrent::util::format_size(t.size),
                    ];
                    if let Some(e) = t.error {
                        details.push(e);
                    } else {
                        details.push(format!("↓ {}", speed(t.download_speed)));
                        details.push(format!("↑ {}", speed(t.upload_speed)));
                        details.push(if t.seeds == 1 {
                            "1 seed".to_string()
                        } else {
                            format!("{} seeds", t.seeds)
                        });
                        if t.eta > 0 && t.eta < 8_640_000 {
                            details.push(format!("ETA {}", countdown(t.eta)));
                        }
                    }
                    let (h1, h2) = (t.hash.clone(), t.hash.clone());
                    let folder = std::path::Path::new(&t.content_path)
                        .parent()
                        .map(std::path::Path::to_path_buf)
                        .filter(|p| p.is_dir());
                    let eid = |w: &str| {
                        let id = format!("tr-{}-{w}-{i}", client.as_str());
                        ElementId::from(SharedString::from(id))
                    };
                    list =
                        list.child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(12.0))
                                .px(px(16.0))
                                .py(px(12.0))
                                .border_b_1()
                                .border_color(hairline(0.05))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(div().truncate().child(SharedString::from(t.name)))
                                        .child(caption(theme, details.join(" · ")).truncate())
                                        .child(
                                            div()
                                                .mt(px(4.0))
                                                .h(px(4.0))
                                                .w_full()
                                                .max_w(px(520.0))
                                                .rounded_full()
                                                .bg(ink(0.1))
                                                .child(
                                                    div()
                                                        .h_full()
                                                        .w(gpui::relative(progress))
                                                        .rounded_full()
                                                        .bg(bar_color),
                                                ),
                                        ),
                                )
                                .child(
                                    btn_ghost(theme, if paused { "Resume" } else { "Pause" })
                                        .id(eid("toggle"))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let action = if paused {
                                                TransferAction::Resume
                                            } else {
                                                TransferAction::Pause
                                            };
                                            this.transfer_action(client, h1.clone(), action, cx);
                                        })),
                                )
                                .child(btn_ghost(theme, "Remove").id(eid("rm")).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.ui.confirm =
                                            Some(TorConfirm::RemoveTransfer(client, h2.clone()));
                                        cx.notify();
                                    }),
                                ))
                                .children(folder.map(|f| {
                                    btn_ghost(theme, "Open folder").id(eid("open")).on_click(
                                        cx.listener(move |_, _, _, _| {
                                            let _ = seiton_platform::shell::open_path(&f);
                                        }),
                                    )
                                }))
                                .child(status),
                        );
                }
            }
        }
        div()
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(section_head(theme, title, None))
            .child(list)
    }

    pub(super) fn transfer_action(
        &mut self,
        client: seiton_torrent::ClientKind,
        hash: String,
        action: TransferAction,
        cx: &mut Context<Self>,
    ) {
        let svc = self.tor_svc(cx);
        let task = gpui_tokio::Tokio::spawn(cx, async move {
            svc.transfer_action(client, hash, action).await
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                let err = match r {
                    Ok(Ok(())) => None,
                    Ok(Err(e)) => Some(e),
                    Err(e) => Some(e.to_string()),
                };
                if let Some(e) = err {
                    this.state.update(cx, |s, _| s.flash(e, true));
                }
                // Refresh at the next poll; mark the list stale now.
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_rows_say_what_they_wait_for() {
        use seiton_torrent::ClientKind::{QBittorrent, Transmission};
        use seiton_torrent::download::DownloadRequest;
        let job = |state, last_error: Option<&str>| DownloadRequest {
            state,
            client: QBittorrent,
            last_error: last_error.map(Into::into),
            ..Default::default()
        };
        let wait = |starting| seiton_torrent::ClientWait {
            client: QBittorrent,
            starting,
            jobs: 3,
            can_start: true,
        };
        let pill = |d: &DownloadRequest, offline, w: Option<&seiton_torrent::ClientWait>| {
            download_pill(d.state, queue_wait(d, offline, w), d.client).0
        };
        let queued = job(DownloadState::Queued, None);
        assert_eq!(pill(&queued, false, None), "Queued");
        assert_eq!(pill(&queued, true, None), "Waiting for network");
        assert_eq!(
            pill(&queued, false, Some(&wait(false))),
            "Waiting for qBittorrent"
        );
        assert_eq!(
            pill(&queued, false, Some(&wait(true))),
            "Starting qBittorrent"
        );
        // A real error keeps its retry countdown; another client's wait is not this job's.
        let erred = job(DownloadState::Queued, Some("HTTP 500"));
        assert_eq!(pill(&erred, false, Some(&wait(false))), "Queued");
        let other = seiton_torrent::ClientWait {
            client: Transmission,
            ..wait(false)
        };
        assert_eq!(pill(&queued, false, Some(&other)), "Queued");
        let held = job(DownloadState::Held, None);
        assert_eq!(pill(&held, false, Some(&wait(false))), "On hold");
        assert_eq!(queue_wait(&held, true, None), None);
        assert_eq!(
            download_pill(DownloadState::Failed, None, QBittorrent),
            ("Failed".to_string(), PillTone::Danger)
        );

        assert_eq!(
            client_wait_text(&wait(false)),
            "qBittorrent is not reachable · 3 waiting"
        );
        let one = seiton_torrent::ClientWait {
            jobs: 1,
            ..wait(false)
        };
        assert_eq!(
            client_wait_text(&one),
            "qBittorrent is not reachable · 1 waiting"
        );
        assert_eq!(
            client_wait_text(&wait(true)),
            "Starting qBittorrent\u{2026}"
        );
    }

    #[test]
    fn held_downloads_say_where_they_went() {
        use crate::torrent_service::queued_text;
        assert_eq!(queued_text(1, false), "Queued 1 torrent");
        assert_eq!(queued_text(3, false), "Queued 3 torrents");
        assert_eq!(
            queued_text(2, true),
            "Added 2 torrents to queue \u{2014} start them in Torrents \u{203a} Downloads"
        );
        assert_eq!(
            queued_text(1, true),
            "Added 1 torrent to queue \u{2014} start it in Torrents \u{203a} Downloads"
        );
    }
}
