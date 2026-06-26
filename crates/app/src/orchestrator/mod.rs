//! 编排（v2 以账号为中心）：每账号按 cron 触发 scan/monitor/reclaim；
//! 账号内多下载器加权分配；安全引擎贯穿（spec 2026-06-27）。无状态不变。

pub mod alloc;
pub mod assemble;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use autopt_core::model::{tags, DownloadSource, ManagedView};
use autopt_core::scoring;
use autopt_downloader::{AddOpts, Downloader, Source};
use autopt_notify::{Notification, NotifKind};
use autopt_site::SearchQuery;
use serde::Serialize;

use crate::config::{AccountConfig, DownloaderConfig, ReclaimMode, SiteTypeConfig};
use crate::orchestrator::assemble::{assemble, first_attach_adoption, AssembleParams};
use crate::state::AppState;

/// 回收预览项（dry-run 安全）。
#[derive(Debug, Clone, Serialize)]
pub struct ReclaimItem {
    pub account_id: String,
    pub downloader_id: String,
    pub info_hash: String,
    pub name: String,
    pub size_bytes: u64,
    pub value_per_gb: f64,
    pub reason: String,
    pub would_delete: bool,
}

pub struct Orchestrator {
    pub state: AppState,
}

impl Orchestrator {
    pub fn new(state: AppState) -> Self {
        Orchestrator { state }
    }

    fn assemble_params(acct: &AccountConfig, dl: &DownloaderConfig, st: &SiteTypeConfig) -> AssembleParams {
        AssembleParams {
            scope: dl.management_scope.clone(),
            min_seed_secs: acct.min_seed_secs(st),
            target_ratio: acct.target_ratio(st),
        }
    }

    /// 拼装某账号在某下载器的在管视图（实时）。
    async fn assemble_dl(
        &self,
        client: &dyn Downloader,
        acct: &AccountConfig,
        dl: &DownloaderConfig,
        st: &SiteTypeConfig,
    ) -> Vec<ManagedView> {
        let list = match client.list().await {
            Ok(l) => l,
            Err(e) => {
                self.state.log("error", format!("列举 {}/{} 失败: {e}", acct.id, dl.id));
                return vec![];
            }
        };
        // 首次自动接管
        if let Some(hashes) = first_attach_adoption(&list, dl.adopt_existing_on_first_attach) {
            self.adopt(client, &hashes, acct).await;
        }
        let list = if dl.adopt_existing_on_first_attach {
            client.list().await.unwrap_or(list)
        } else {
            list
        };
        assemble(&list, &acct.kind, &Self::assemble_params(acct, dl, st))
    }

    /// 公开包装：拼装某账号某下载器的在管视图（供 HTTP 层用）。
    pub async fn assemble_dl_pub(
        &self,
        client: &dyn Downloader,
        acct: &AccountConfig,
        dl: &DownloaderConfig,
        st: &SiteTypeConfig,
    ) -> Vec<ManagedView> {
        self.assemble_dl(client, acct, dl, st).await
    }

    /// 给一批种子打账号标签纳管。
    pub async fn adopt(&self, client: &dyn Downloader, hashes: &[String], acct: &AccountConfig) {
        if hashes.is_empty() {
            return;
        }
        let tagset = vec![tags::ROOT.to_string(), tags::site(&acct.kind), acct.tag()];
        match client.add_tags(hashes, &tagset).await {
            Ok(_) => {
                self.state.log("info", format!("账号 {} 接管 {} 个现有种子", acct.id, hashes.len()));
                self.state.notify(
                    Notification::new(NotifKind::Adopted, crate::util::now_secs())
                        .var("downloader", &acct.id)
                        .var("count", hashes.len().to_string()),
                );
            }
            Err(e) => self.state.log("error", format!("接管失败 {}: {e}", acct.id)),
        }
    }

    /// 手动一键接管账号某下载器的全部未纳管种子。
    pub async fn manual_adopt(&self, account_id: &str, downloader_id: &str) -> anyhow::Result<usize> {
        let cfg = self.state.config.read().await.clone();
        let acct = cfg
            .account(account_id)
            .ok_or_else(|| anyhow::anyhow!("账号不存在"))?;
        let accounts = self.state.accounts.read().await;
        let rt = accounts
            .iter()
            .find(|a| a.id == account_id)
            .ok_or_else(|| anyhow::anyhow!("账号未连接"))?;
        let dl = rt
            .downloaders
            .iter()
            .find(|d| d.id == downloader_id)
            .ok_or_else(|| anyhow::anyhow!("下载器未连接"))?;
        let list = dl.client.list().await?;
        let hashes = assemble::manual_adoption(&list);
        let n = hashes.len();
        self.adopt(dl.client.as_ref(), &hashes, acct).await;
        Ok(n)
    }

    /// 扫描一个账号：搜站点 → 优选规则 → 准入 → 加权选下载器 → 加种。
    pub async fn scan_account(&self, account_id: &str) -> anyhow::Result<usize> {
        let cfg = self.state.config.read().await.clone();
        let Some(acct) = cfg.account(account_id).cloned() else {
            return Ok(0);
        };
        let Some(st) = cfg.site_type(&acct.kind).cloned() else {
            return Ok(0);
        };

        // 取该账号运行态快照
        let (site, dl_clients): (Arc<dyn autopt_site::SiteAdapter>, Vec<(String, Arc<dyn Downloader>)>) = {
            let accounts = self.state.accounts.read().await;
            let Some(rt) = accounts.iter().find(|a| a.id == account_id) else {
                return Ok(0);
            };
            (
                rt.site.clone(),
                rt.downloaders.iter().map(|d| (d.id.clone(), d.client.clone())).collect(),
            )
        };
        if dl_clients.is_empty() {
            return Ok(0);
        }

        // 现有 tid（跨该账号所有下载器）用于去重
        let mut existing: HashSet<String> = HashSet::new();
        // 各下载器当前用量（本账号标签内）+ 容量
        let mut dl_used: Vec<u64> = Vec::with_capacity(dl_clients.len());
        for (dl_id, client) in &dl_clients {
            let dl_cfg = acct.downloader(dl_id);
            let views = if let Some(dc) = dl_cfg {
                self.assemble_dl(client.as_ref(), &acct, dc, &st).await
            } else {
                vec![]
            };
            for v in &views {
                if !v.torrent_id.is_empty() {
                    existing.insert(v.torrent_id.clone());
                }
            }
            dl_used.push(views.iter().map(|v| v.size_bytes).sum());
        }

        // 搜索候选
        let q = SearchQuery {
            page: 1,
            page_size: 50,
            ..Default::default()
        };
        let candidates = match site.search(&q).await {
            Ok(c) => c,
            Err(e) => {
                self.state.log("error", format!("账号 {} 搜索失败: {e}", acct.id));
                return Ok(0);
            }
        };

        let mut added = 0usize;
        let mut hit = 0usize;
        for c in candidates {
            if existing.contains(&c.torrent_id) {
                continue;
            }
            let ctx = serde_json::to_value(&c).unwrap_or_default();
            if !acct.admission_rules.evaluate(&ctx).matched {
                continue;
            }
            hit += 1;
            self.state.log(
                "info",
                format!("账号 {} 命中候选: [{}] {} ({:.2}GiB)", acct.id, c.torrent_id, c.name, c.size_gb),
            );
            if added >= acct.max_add_per_cycle as usize {
                continue;
            }
            // 加权选下载器（仅 auto_download 开、有空间者）
            let bindings: Vec<alloc::Binding> = acct
                .downloaders
                .iter()
                .enumerate()
                .filter(|(_, d)| d.enabled && d.auto_download)
                .map(|(i, d)| alloc::Binding {
                    index: i,
                    weight: d.weight,
                    used: dl_used.get(idx_of(&dl_clients, &d.id)).copied().unwrap_or(0),
                    capacity_cap: d.capacity_cap,
                    reserve: d.reserve_bytes,
                })
                .collect();
            let Some(pick) = alloc::select(&bindings, c.size_bytes) else {
                continue; // 无可用下载器
            };
            let dl_cfg = &acct.downloaders[pick];
            let Some((_, client)) = dl_clients.iter().find(|(id, _)| id == &dl_cfg.id) else {
                continue;
            };
            match self.download_one(site.as_ref(), &c.torrent_id, &acct, dl_cfg, client.as_ref()).await {
                Ok(_) => {
                    added += 1;
                    if let Some(u) = dl_used.get_mut(idx_of(&dl_clients, &dl_cfg.id)) {
                        *u += c.size_bytes;
                    }
                    self.state.notify(
                        Notification::new(NotifKind::TorrentAdded, crate::util::now_secs())
                            .var("site", &acct.kind)
                            .var("torrent_id", &c.torrent_id)
                            .var("name", &c.name)
                            .var("size_gb", format!("{:.2}", c.size_gb))
                            .var("downloader", &dl_cfg.id),
                    );
                }
                Err(e) => self.state.log("error", format!("加种失败 [{}]: {e}", c.torrent_id)),
            }
        }
        if hit > 0 {
            self.state.notify(
                Notification::new(NotifKind::ScanResult, crate::util::now_secs())
                    .var("candidates", hit.to_string())
                    .var("added", added.to_string()),
            );
        }
        Ok(added)
    }

    async fn download_one(
        &self,
        site: &dyn autopt_site::SiteAdapter,
        torrent_id: &str,
        acct: &AccountConfig,
        dl: &DownloaderConfig,
        client: &dyn Downloader,
    ) -> anyhow::Result<()> {
        let src = match site.gen_download(torrent_id).await? {
            DownloadSource::Url(u) => Source::Url(u),
            DownloadSource::Bytes(b) => Source::Bytes(b),
        };
        let opts = AddOpts {
            save_path: dl.save_path.clone(),
            category: dl.category.clone(),
            tags: vec![tags::ROOT.to_string(), tags::site(&acct.kind), acct.tag(), tags::tid(torrent_id)],
            paused: dl.paused_on_add,
        };
        client.add(src, &opts).await?;
        self.state.log("info", format!("账号 {} 已加种 [{}] @ {}", acct.id, torrent_id, dl.id));
        let _ = self
            .state
            .store
            .append_audit(crate::util::now_secs(), "add", &format!("{}:{}:{}", acct.id, dl.id, torrent_id))
            .await;
        Ok(())
    }

    /// 回收一个账号（按下载器，dry-run/live 取下载器级配置）。
    pub async fn reclaim_account(&self, account_id: &str) -> anyhow::Result<()> {
        let cfg = self.state.config.read().await.clone();
        let Some(acct) = cfg.account(account_id).cloned() else {
            return Ok(());
        };
        let Some(st) = cfg.site_type(&acct.kind).cloned() else {
            return Ok(());
        };
        let w = acct.weights();

        let dl_clients: Vec<(String, Arc<dyn Downloader>)> = {
            let accounts = self.state.accounts.read().await;
            let Some(rt) = accounts.iter().find(|a| a.id == account_id) else {
                return Ok(());
            };
            rt.downloaders.iter().map(|d| (d.id.clone(), d.client.clone())).collect()
        };

        let mut preview: Vec<ReclaimItem> = vec![];
        for (dl_id, client) in &dl_clients {
            let Some(dl) = acct.downloader(dl_id) else { continue };
            let managed = self.assemble_dl(client.as_ref(), &acct, dl, &st).await;
            let available = client.free_space(None).await.ok().flatten().unwrap_or(0);
            let need = compute_need_bytes(dl, available);
            let ranked = scoring::rank_candidates(&managed, &w, acct.allow_break_hnr);
            let to_delete: HashSet<usize> = if need > 0 {
                scoring::select_for_space(&managed, &ranked, need, acct.eviction, &w)
                    .into_iter()
                    .collect()
            } else {
                HashSet::new()
            };

            // dry-run 预览 / live 实删
            for &i in ranked.iter().take(20) {
                let m = &managed[i];
                preview.push(ReclaimItem {
                    account_id: acct.id.clone(),
                    downloader_id: dl_id.clone(),
                    info_hash: m.info_hash.clone(),
                    name: m.name.clone(),
                    size_bytes: m.size_bytes,
                    value_per_gb: scoring::value_per_gb(m, &w),
                    reason: if to_delete.contains(&i) {
                        "空间压力 / 低单位空间收益".into()
                    } else {
                        "候选（当前无压力）".into()
                    },
                    would_delete: to_delete.contains(&i),
                });
            }

            if dl.reclaim_mode == ReclaimMode::Live {
                let mut freed = 0u64;
                let mut done = 0usize;
                for &i in &to_delete {
                    let m = &managed[i];
                    if let Err(e) = client.delete(&m.info_hash, true).await {
                        self.state.log("error", format!("删除失败 {}: {e}", m.name));
                    } else {
                        self.state.log("warn", format!("已回收(真删) {}", m.name));
                        freed += m.size_bytes;
                        done += 1;
                        self.state.notify(
                            Notification::new(NotifKind::TorrentDeleted, crate::util::now_secs())
                                .var("name", &m.name)
                                .var("size_gb", format!("{:.2}", m.size_gb))
                                .var("reason", "空间压力"),
                        );
                    }
                }
                if done > 0 {
                    self.state.notify(
                        Notification::new(NotifKind::ReclaimExecuted, crate::util::now_secs())
                            .var("count", done.to_string())
                            .var("freed_gb", format!("{:.2}", freed as f64 / 1_073_741_824.0)),
                    );
                }
            } else if !to_delete.is_empty() {
                let names: Vec<String> = to_delete.iter().take(8).map(|&i| managed[i].name.clone()).collect();
                self.state.notify(
                    Notification::new(NotifKind::ReclaimPreview, crate::util::now_secs())
                        .var("count", to_delete.len().to_string())
                        .var("names", names.join("、")),
                );
            }
        }
        *self.state.reclaim_preview.write().await = preview;
        Ok(())
    }

    /// 调度：单 ticker 每 30s 检查各账号各 cron 是否到点。
    pub fn spawn(self: Arc<Self>) {
        tokio::spawn(async move {
            loop {
                self.tick().await;
                tokio::time::sleep(Duration::from_secs(30)).await;
            }
        });
    }

    async fn tick(&self) {
        let now = crate::util::now_secs();
        let cfg = self.state.config.read().await.clone();
        for acct in cfg.accounts.iter().filter(|a| a.enabled) {
            let st = match cfg.site_type(&acct.kind) {
                Some(s) => s,
                None => continue,
            };
            let jobs = [
                ("scan", acct.scan_cron(st).to_string()),
                ("reclaim", acct.reclaim_cron(st).to_string()),
            ];
            for (job, cron) in jobs {
                let key = format!("{}:{}", acct.id, job);
                let mut sched = self.state.schedule.write().await;
                let entry = sched.entry(key.clone()).or_default();
                let due = entry.last == 0
                    || crate::cronutil::next_after(&cron, entry.last).map(|n| n <= now).unwrap_or(false);
                if due {
                    entry.last = now;
                    entry.next = crate::cronutil::next_after(&cron, now).unwrap_or(0);
                    drop(sched);
                    if job == "scan" {
                        if let Err(e) = self.scan_account(&acct.id).await {
                            self.state.log("error", format!("账号 {} 扫描出错: {e}", acct.id));
                        }
                    } else if let Err(e) = self.reclaim_account(&acct.id).await {
                        self.state.log("error", format!("账号 {} 回收出错: {e}", acct.id));
                    }
                } else {
                    entry.next = crate::cronutil::next_after(&cron, entry.last).unwrap_or(0);
                }
            }
        }
    }
}

fn idx_of(dls: &[(String, Arc<dyn Downloader>)], id: &str) -> usize {
    dls.iter().position(|(i, _)| i == id).unwrap_or(0)
}

/// 计算某下载器需腾出的字节数（reserve 之下即回收）。
pub fn compute_need_bytes(dl: &DownloaderConfig, available: u64) -> u64 {
    let target = dl.reserve_bytes.saturating_add(dl.buffer_bytes);
    target.saturating_sub(available)
}

#[cfg(test)]
mod tests {
    use super::*;
    use autopt_core::scope::ManagementScope;

    fn dl(reserve: u64, buffer: u64) -> DownloaderConfig {
        DownloaderConfig {
            id: "d".into(),
            kind: "qbittorrent".into(),
            url: String::new(),
            username: String::new(),
            password_enc: String::new(),
            capacity_cap: None,
            save_path: None,
            category: None,
            management_scope: ManagementScope::default(),
            weight: 1.0,
            reserve_bytes: reserve,
            buffer_bytes: buffer,
            auto_download: true,
            reclaim_mode: ReclaimMode::DryRun,
            paused_on_add: true,
            adopt_existing_on_first_attach: false,
            enabled: true,
        }
    }

    const GB: u64 = 1_073_741_824;

    #[test]
    fn need_bytes() {
        assert_eq!(compute_need_bytes(&dl(10 * GB, 0), 5 * GB), 5 * GB);
        assert_eq!(compute_need_bytes(&dl(10 * GB, 0), 100 * GB), 0);
        assert_eq!(compute_need_bytes(&dl(10 * GB, 5 * GB), 12 * GB), 3 * GB);
    }
}
