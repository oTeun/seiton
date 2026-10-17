//! Auto-downloader (13): rules, profiles, queue items and runs.

use super::{RunSummary, TorrentEvent, TorrentService};
use crate::autodl::{
    Action, AutoDlItem, AutoDlProfile, AutoDlRule, NormalizedTorrent, RunInput, SimulationResult,
    plan_delayed, plan_run, release_group_to_resolutions, validate_profile, validate_rule,
};
use crate::download::{DownloadOrigin, DownloadRequest, DownloadState};
use crate::lookup::mapping_offset;
use crate::model::{AnimeLookup, MediaId, TorrentItem};
use crate::notify;
use crate::search::search_url;
use crate::settings::{ClientKind, TorrentSettings};
use seiton_core::AiringStatus;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

impl TorrentService {
    // ---- auto-downloader -------------------------------------------------------------------

    pub fn rules(&self) -> Vec<AutoDlRule> {
        self.inner.db.rules().unwrap_or_default()
    }

    /// Validate and save a rule; returns its id.
    pub fn save_rule(&self, rule: AutoDlRule) -> Result<i64, String> {
        validate_rule(&rule)?;
        let mut rule = rule;
        if rule.comparison_title.trim().is_empty() {
            rule.comparison_title = self
                .anime_lookup()
                .anime(rule.media_id)
                .map(|a| a.romaji_title.clone())
                .unwrap_or_default();
        }
        let id = self
            .inner
            .db
            .save_rule(&rule, self.now())
            .map_err(|e| e.to_string())?;
        self.emit(TorrentEvent::AutoDlChanged);
        Ok(id)
    }

    pub fn delete_rule(&self, id: i64) {
        self.report(self.inner.db.delete_rule(id));
        self.emit(TorrentEvent::AutoDlChanged);
    }

    /// "Remove no longer airing media": rules whose media is FINISHED.
    pub fn remove_finished_rules(&self) -> usize {
        let lookup = self.anime_lookup();
        let mut n = 0;
        for r in self.rules() {
            if lookup
                .anime(r.media_id)
                .is_some_and(|a| a.status == Some(AiringStatus::Finished))
            {
                self.report(self.inner.db.delete_rule(r.id));
                n += 1;
            }
        }
        self.emit(TorrentEvent::AutoDlChanged);
        n
    }

    pub fn profiles(&self) -> Vec<AutoDlProfile> {
        self.inner.db.profiles().unwrap_or_default()
    }

    pub fn save_profile(&self, p: AutoDlProfile) -> Result<i64, String> {
        validate_profile(&p)?;
        let id = self.inner.db.save_profile(&p).map_err(|e| e.to_string())?;
        self.emit(TorrentEvent::AutoDlChanged);
        Ok(id)
    }

    pub fn delete_profile(&self, id: i64) {
        self.report(self.inner.db.delete_profile(id));
        self.emit(TorrentEvent::AutoDlChanged);
    }

    pub fn autodl_items(&self) -> Vec<AutoDlItem> {
        self.inner.db.items().unwrap_or_default()
    }

    pub fn remove_autodl_item(&self, id: i64) {
        self.report(self.inner.db.delete_item(id));
        self.emit(TorrentEvent::AutoDlChanged);
    }

    /// Queue tab "Download": hand a manual item to the client with its rule's destination.
    pub fn download_autodl_item(&self, id: i64) {
        let Some(item) = self.autodl_items().into_iter().find(|i| i.id == id) else {
            return;
        };
        let rules = self.rules();
        let dest = rules
            .iter()
            .find(|r| r.id == item.rule_id)
            .map(|r| r.destination.clone());
        let torrent = item
            .torrent()
            .map(|t| t.item)
            .unwrap_or_else(|| TorrentItem {
                title: item.torrent_name.clone(),
                link: item.link.clone(),
                magnet: Some(item.magnet.clone()).filter(|m| !m.is_empty()),
                info_hash: Some(item.hash.clone()).filter(|h| !h.is_empty()),
                ..Default::default()
            });
        self.enqueue_rule_download(&torrent, &item, dest);
        self.emit(TorrentEvent::DownloadsChanged);
        self.wake();
    }

    pub(super) fn enqueue_rule_download(
        &self,
        t: &TorrentItem,
        item: &AutoDlItem,
        dest: Option<PathBuf>,
    ) {
        let mut req = DownloadRequest::from_item(
            t,
            Some(item.media_id),
            Some((item.episode, item.episode)),
            DownloadOrigin::Rule,
        );
        req.rule_id = Some(item.rule_id);
        req.autodl_item_id = Some(item.id);
        req.destination = dest;
        req.client = self.settings_snapshot().download.client;
        self.report(self.inner.db.enqueue_download(&req, self.now()));
    }

    /// "Check RSS feed": run the auto-downloader now.
    pub fn run_autodl_now(&self) {
        self.state().pending.autodl = true;
        self.wake();
    }

    /// Simulation for one rule (13.10): nothing is written.
    pub async fn simulate(&self, rule_id: i64) -> Vec<SimulationResult> {
        self.autodl_run(true, Some(vec![rule_id])).await.1
    }

    // ---- auto-downloader run (13.3) ----------------------------------------------------------

    pub(super) async fn autodl_run(
        &self,
        simulation: bool,
        rule_ids: Option<Vec<i64>>,
    ) -> (RunSummary, Vec<SimulationResult>) {
        let s = self.settings_snapshot();
        let mut summary = RunSummary::default();
        let mut sim = Vec::new();
        if !s.autodl.enabled && !simulation {
            return (summary, sim);
        }
        let now = self.now();
        let mut rules: Vec<AutoDlRule> = self.rules().into_iter().filter(|r| r.enabled).collect();
        if let Some(ids) = &rule_ids {
            rules.retain(|r| ids.contains(&r.id));
        }
        let profiles = self.profiles();
        let items = self.autodl_items();
        let online = self.state().online;
        let mut actions = Vec::new();
        if !online {
            summary.message = "Auto-downloader waiting for connection".into();
        } else if !rules.is_empty() {
            let torrents = self.autodl_fetch(&rules, &profiles, &s).await;
            let existing = self.existing_hashes(&items, s.download.client).await;
            let lookup = self.anime_lookup();
            let offsets: HashMap<MediaId, u32> = rules
                .iter()
                .map(|r| {
                    (
                        r.media_id,
                        mapping_offset(self.inner.db.store(), r.media_id),
                    )
                })
                .collect();
            // #37: downloads still on their way count as handled, manual ones included.
            let downloading: Vec<(MediaId, u32, u32)> = self
                .downloads()
                .into_iter()
                .filter(|d| !matches!(d.state, DownloadState::Failed | DownloadState::Cancelled))
                .filter_map(|d| Some((d.media_id?, d.episode?.0, d.episode?.1)))
                .collect();
            actions = plan_run(&RunInput {
                rules: &rules,
                profiles: &profiles,
                torrents: &torrents,
                existing_hashes: &existing,
                lookup: &lookup,
                offsets: &offsets,
                items: &items,
                downloading: &downloading,
                strict_season_check: s.autodl.strict_season_check,
                now,
            });
        }
        let all_rules = self.rules();
        let delayed = plan_delayed(&items, &all_rules, now, &actions);
        actions.extend(delayed);
        for a in actions {
            self.execute(
                a,
                &all_rules,
                &items,
                simulation,
                &s,
                &mut summary,
                &mut sim,
            );
        }
        if !simulation {
            // D-39: retry queued items whose download failed earlier.
            if s.autodl.download_automatically && online {
                for i in self.autodl_items() {
                    if !i.downloaded
                        && !i.is_delayed
                        && !i.magnet.is_empty()
                        && all_rules.iter().any(|r| r.id == i.rule_id && r.enabled)
                        && !self
                            .downloads()
                            .iter()
                            .any(|d| d.autodl_item_id == Some(i.id) && d.state.is_active())
                    {
                        self.download_autodl_item(i.id);
                    }
                }
            }
            if s.autodl.notify
                && let Some(n) = notify::auto_downloader(
                    summary.downloaded + summary.queued,
                    s.autodl.download_automatically,
                )
            {
                self.emit(TorrentEvent::Notify(n));
            }
            self.emit(TorrentEvent::AutoDlChanged);
            self.emit(TorrentEvent::DownloadsChanged);
        }
        (summary, sim)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn execute(
        &self,
        a: Action,
        rules: &[AutoDlRule],
        items: &[AutoDlItem],
        simulation: bool,
        s: &TorrentSettings,
        summary: &mut RunSummary,
        sim: &mut Vec<SimulationResult>,
    ) {
        let now = self.now();
        let to_item = |t: &NormalizedTorrent, base: AutoDlItem| AutoDlItem {
            link: t.item.link.clone(),
            hash: t.hash(),
            magnet: t
                .item
                .magnet
                .clone()
                .or_else(|| {
                    t.item
                        .info_hash
                        .as_ref()
                        .map(|h| format!("magnet:?xt=urn:btih:{h}"))
                })
                .unwrap_or_default(),
            torrent_name: t.item.title.clone(),
            torrent_json: serde_json::to_string(t).unwrap_or_default(),
            ..base
        };
        match a {
            Action::Delay {
                rule_id,
                media_id,
                episode,
                torrent,
                score,
                delay_until,
            } => {
                summary.delayed += 1;
                if simulation {
                    sim.push(sim_row(rule_id, media_id, episode, &torrent, score, true));
                    return;
                }
                let item = to_item(
                    &torrent,
                    AutoDlItem {
                        rule_id,
                        media_id,
                        episode,
                        is_delayed: true,
                        delay_until: Some(delay_until),
                        score,
                        ..Default::default()
                    },
                );
                self.report(self.inner.db.save_item(&item, now));
            }
            Action::Upgrade {
                item_id,
                torrent,
                score,
            } => {
                if simulation {
                    return;
                }
                if let Some(old) = items.iter().find(|i| i.id == item_id) {
                    let item = to_item(
                        &torrent,
                        AutoDlItem {
                            score,
                            ..old.clone()
                        },
                    );
                    self.report(self.inner.db.save_item(&item, now));
                }
            }
            Action::Download {
                rule_id,
                media_id,
                episode,
                torrent,
                score,
                item_id,
            } => {
                // Re-check: a non-delayed item for this episode may exist by now.
                let current = self.autodl_items();
                if current.iter().any(|i| {
                    i.media_id == media_id
                        && i.episode == episode
                        && !i.is_delayed
                        && Some(i.id) != item_id
                }) {
                    return;
                }
                if simulation {
                    sim.push(sim_row(rule_id, media_id, episode, &torrent, score, false));
                    if s.autodl.download_automatically {
                        summary.downloaded += 1
                    } else {
                        summary.queued += 1
                    }
                    return;
                }
                let base = item_id
                    .and_then(|id| current.iter().find(|i| i.id == id).cloned())
                    .unwrap_or(AutoDlItem {
                        rule_id,
                        media_id,
                        episode,
                        ..Default::default()
                    });
                let mut item = to_item(
                    &torrent,
                    AutoDlItem {
                        score,
                        is_delayed: false,
                        delay_until: None,
                        downloaded: s.autodl.download_automatically,
                        ..base
                    },
                );
                let Some(id) = self.report(self.inner.db.save_item(&item, now)) else {
                    return;
                };
                item.id = id;
                if s.autodl.download_automatically {
                    let dest = rules
                        .iter()
                        .find(|r| r.id == rule_id)
                        .map(|r| r.destination.clone());
                    self.enqueue_rule_download(&torrent.item, &item, dest);
                    summary.downloaded += 1;
                } else {
                    summary.queued += 1;
                }
            }
        }
    }

    /// 13.4: latest feeds plus group/resolution searches of every provider in use.
    pub(super) async fn autodl_fetch(
        &self,
        rules: &[AutoDlRule],
        profiles: &[AutoDlProfile],
        s: &TorrentSettings,
    ) -> Vec<NormalizedTorrent> {
        let sources = self.sources();
        let mut ids: Vec<String> = s.autodl.sources.clone();
        for r in rules {
            ids.extend(r.providers.iter().cloned());
            for p in crate::autodl::rule_profiles(r, profiles) {
                ids.extend(p.providers.iter().cloned());
            }
        }
        let mut seen = HashSet::new();
        ids.retain(|i| seen.insert(i.clone()));
        let default = ids.first().cloned().unwrap_or_default();
        let mut pool: Vec<TorrentItem> = Vec::new();
        for id in ids {
            let Some(src) = sources.iter().find(|x| x.id == id) else {
                continue;
            };
            match self.fetch_latest_items(src).await {
                Ok(items) => pool.extend(items),
                Err(e) => tracing::warn!("auto-downloader: {id}: {e}"),
            }
            let relevant: Vec<&AutoDlRule> = rules
                .iter()
                .filter(|r| {
                    if !r.providers.is_empty() {
                        return r.providers.contains(&id);
                    }
                    let ps = crate::autodl::rule_profiles(r, profiles);
                    let pp: Vec<&String> = ps.iter().flat_map(|p| p.providers.iter()).collect();
                    if !pp.is_empty() {
                        pp.contains(&&id)
                    } else {
                        id == default
                    }
                })
                .collect();
            let Some(template) = src.search_url.clone().filter(|t| t.contains("%title%")) else {
                continue;
            };
            for (group, resolutions) in release_group_to_resolutions(&relevant, profiles) {
                let mut found = false;
                for r in resolutions.iter().take(2) {
                    if r == "-" {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if let Ok(items) = self
                        .fetch_items(src, &search_url(&template, &format!("{group} {r}")))
                        .await
                    {
                        found |= !items.is_empty();
                        pool.extend(items);
                    }
                }
                if !found {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    if let Ok(items) = self.fetch_items(src, &search_url(&template, &group)).await {
                        pool.extend(items);
                    }
                }
            }
        }
        let mut hashes = HashSet::new();
        pool.into_iter()
            .filter(|t| t.info_hash.is_some())
            .filter(|t| hashes.insert(t.info_hash.clone().unwrap_or_default().to_ascii_lowercase()))
            .map(NormalizedTorrent::new)
            .collect()
    }

    pub(super) async fn existing_hashes(
        &self,
        items: &[AutoDlItem],
        kind: ClientKind,
    ) -> HashSet<String> {
        let mut set: HashSet<String> = self.archive_set().hashes;
        set.extend(
            self.inner
                .db
                .handed_off_hashes()
                .unwrap_or_default()
                .into_iter()
                .map(|h| h.to_ascii_lowercase()),
        );
        set.extend(
            items
                .iter()
                .filter(|i| !i.is_delayed && !i.hash.is_empty())
                .map(|i| i.hash.to_ascii_lowercase()),
        );
        if let Some(c) = self.client_for(kind) {
            match c.list().await {
                Ok(list) => set.extend(list.into_iter().map(|t| t.hash)),
                Err(e) => tracing::warn!("auto-downloader: could not list client torrents: {e}"),
            }
        }
        set
    }
}

fn sim_row(
    rule_id: i64,
    media_id: MediaId,
    episode: u32,
    t: &NormalizedTorrent,
    score: i32,
    is_delayed: bool,
) -> SimulationResult {
    SimulationResult {
        rule_id,
        media_id,
        episode,
        link: t.item.link.clone(),
        hash: t.hash(),
        torrent_name: t.item.title.clone(),
        score,
        source_id: t.source_id.clone(),
        is_delayed,
    }
}
