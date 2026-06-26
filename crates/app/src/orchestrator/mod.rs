//! 编排：无状态 Jobs（scan / monitor / reclaim[dry-run]）+ 调度循环（spec §5）。

pub mod assemble;

use std::sync::Arc;
use std::time::Duration;

use autopt_core::model::{tags, DownloadSource, ManagedView};
use autopt_core::scoring::{self, ScoringWeights};
use autopt_downloader::{AddOpts, Downloader, Source};
use autopt_notify::{Notification, NotifKind};
use autopt_site::SearchQuery;
use serde::Serialize;

use crate::config::{Config, ReclaimMode, ReclaimTiming};
use crate::orchestrator::assemble::{assemble, first_attach_adoption, AssembleParams};
use crate::state::AppState;

/// 回收预览中的一项（dry-run 安全）。
#[derive(Debug, Clone, Serialize)]
pub struct ReclaimItem {
    pub info_hash: String,
    pub name: String,
    pub size_bytes: u64,
    pub value: f64,
    pub value_per_gb: f64,
    pub reason: String,
    /// 在当前空间压力下是否会被删（dry-run）。
    pub would_delete: bool,
}

pub struct Orchestrator {
    pub state: AppState,
}

impl Orchestrator {
    pub fn new(state: AppState) -> Self {
        Orchestrator { state }
    }

    fn site_default(cfg: &Config) -> String {
        cfg.sites
            .first()
            .map(|s| s.id.clone())
            .unwrap_or_else(|| "mteam".to_string())
    }

    /// 拼装全部下载器的在管视图（先按需接管，再过滤拼装）。
    pub async fn assemble_all(&self) -> Vec<ManagedView> {
        let cfg = self.state.config.read().await.clone();
        let p = AssembleParams {
            scope: cfg.prefs.management_scope.clone(),
            min_seed_secs: cfg.prefs.min_seed_secs,
            target_ratio: cfg.prefs.target_ratio,
        };
        let site_default = Self::site_default(&cfg);
        let dls = self.state.downloaders.read().await.clone();
        let mut out = vec![];
        for d in dls.iter() {
            let list = match d.list().await {
                Ok(l) => l,
                Err(e) => {
                    self.state.log("error", format!("列举 {} 失败: {e}", d.id()));
                    continue;
                }
            };
            // 首次自动接管
            if let Some(hashes) = first_attach_adoption(&list, cfg.prefs.adopt_existing_on_first_attach)
            {
                self.adopt(d.as_ref(), &hashes, &site_default).await;
            }
            // 重新拉一次以反映标签（若刚接管）
            let list = if cfg.prefs.adopt_existing_on_first_attach {
                d.list().await.unwrap_or(list)
            } else {
                list
            };
            out.extend(assemble(&list, &site_default, &p));
        }
        out
    }

    /// 给一批种子打 autopt 标签纳管。
    pub async fn adopt(&self, d: &dyn Downloader, hashes: &[String], site_default: &str) {
        if hashes.is_empty() {
            return;
        }
        let tagset = vec![tags::ROOT.to_string(), tags::site(site_default)];
        match d.add_tags(hashes, &tagset).await {
            Ok(_) => {
                self.state.log(
                    "info",
                    format!("已接管 {} 个现有种子到 {}", hashes.len(), d.id()),
                );
                self.state.notify(
                    Notification::new(NotifKind::Adopted, crate::util::now_secs())
                        .var("downloader", d.id())
                        .var("count", hashes.len().to_string()),
                );
                let _ = self
                    .state
                    .store
                    .append_audit(
                        crate::util::now_secs(),
                        "adopt",
                        &format!("{} 个种子 @ {}", hashes.len(), d.id()),
                    )
                    .await;
            }
            Err(e) => self.state.log("error", format!("接管失败 @ {}: {e}", d.id())),
        }
    }

    /// 手动一键接管某下载器全部未纳管种子。
    pub async fn manual_adopt(&self, downloader_id: &str) -> anyhow::Result<usize> {
        let cfg = self.state.config.read().await.clone();
        let site_default = Self::site_default(&cfg);
        let dls = self.state.downloaders.read().await.clone();
        let d = dls
            .iter()
            .find(|d| d.id() == downloader_id)
            .ok_or_else(|| anyhow::anyhow!("下载器不存在: {downloader_id}"))?;
        let list = d.list().await?;
        let hashes = assemble::manual_adoption(&list);
        let n = hashes.len();
        self.adopt(d.as_ref(), &hashes, &site_default).await;
        Ok(n)
    }

    /// 扫描站点 → 规则筛选 → 准入 →（可选）加种。
    pub async fn scan_cycle(&self) -> anyhow::Result<usize> {
        let cfg = self.state.config.read().await.clone();
        let sites = self.state.sites.read().await.clone();
        let dls = self.state.downloaders.read().await.clone();
        if sites.is_empty() || dls.is_empty() {
            return Ok(0);
        }
        let managed = self.assemble_all().await;
        let existing: std::collections::HashSet<String> =
            managed.iter().map(|m| m.torrent_id.clone()).collect();
        let used_by_autopt: u64 = managed.iter().map(|m| m.size_bytes).sum();

        let target = &dls[0];
        let available = target.free_space(None).await.ok().flatten().unwrap_or(u64::MAX);

        let mut added = 0usize;
        let mut hit_count = 0usize;
        for site in sites.iter() {
            let q = SearchQuery {
                page: 1,
                page_size: 50,
                ..Default::default()
            };
            let candidates = match site.search(&q).await {
                Ok(c) => c,
                Err(e) => {
                    self.state.log("error", format!("搜索失败: {e}"));
                    continue;
                }
            };
            for c in candidates {
                if existing.contains(&c.torrent_id) {
                    continue;
                }
                let ctx = serde_json::to_value(&c).unwrap_or_default();
                if !cfg.admission_rules.evaluate(&ctx).matched {
                    continue;
                }
                let params = autopt_core::admission::AdmissionParams {
                    available,
                    in_flight: 0,
                    reserve: cfg.prefs.reserve_bytes,
                    capacity_cap: cfg.prefs.capacity_cap,
                    used_by_autopt: used_by_autopt + (added as u64),
                };
                if params.evaluate(c.size_bytes) != autopt_core::admission::Admission::Admit {
                    continue;
                }
                hit_count += 1;
                self.state.log(
                    "info",
                    format!("命中候选: [{}] {} ({:.2}GiB)", c.torrent_id, c.name, c.size_gb),
                );
                if !cfg.prefs.auto_download {
                    continue; // 仅记录候选，不自动加种
                }
                if added >= cfg.prefs.max_add_per_cycle as usize {
                    break;
                }
                if let Err(e) = self.download_one(site.id(), &c.torrent_id, &cfg, target.as_ref()).await {
                    self.state.log("error", format!("加种失败 [{}]: {e}", c.torrent_id));
                } else {
                    added += 1;
                    self.state.notify(
                        Notification::new(NotifKind::TorrentAdded, crate::util::now_secs())
                            .var("site", site.id())
                            .var("torrent_id", &c.torrent_id)
                            .var("name", &c.name)
                            .var("size_gb", format!("{:.2}", c.size_gb))
                            .var("downloader", target.id()),
                    );
                }
            }
        }
        if hit_count > 0 || added > 0 {
            self.state.notify(
                Notification::new(NotifKind::ScanResult, crate::util::now_secs())
                    .var("candidates", hit_count.to_string())
                    .var("added", added.to_string()),
            );
        }
        Ok(added)
    }

    async fn download_one(
        &self,
        site_id: &str,
        torrent_id: &str,
        cfg: &Config,
        target: &dyn Downloader,
    ) -> anyhow::Result<()> {
        let sites = self.state.sites.read().await.clone();
        let site = sites
            .iter()
            .find(|s| s.id() == site_id)
            .ok_or_else(|| anyhow::anyhow!("站点不存在"))?;
        let src = site.gen_download(torrent_id).await?;
        let src = match src {
            DownloadSource::Url(u) => Source::Url(u),
            DownloadSource::Bytes(b) => Source::Bytes(b),
        };
        let opts = AddOpts {
            save_path: cfg.prefs.save_path.clone(),
            category: cfg.prefs.category.clone(),
            tags: vec![
                tags::ROOT.to_string(),
                tags::site(site_id),
                tags::tid(torrent_id),
            ],
            paused: cfg.prefs.paused_on_add,
        };
        target.add(src, &opts).await?;
        self.state
            .log("info", format!("已加种 [{}] @ {}", torrent_id, target.id()));
        let _ = self
            .state
            .store
            .append_audit(crate::util::now_secs(), "add", &format!("{site_id}:{torrent_id}"))
            .await;
        Ok(())
    }

    /// 回收预览（dry-run）：计算会删哪些，绝不真删（除非 prefs=Live，本会话保持 DryRun）。
    pub async fn reclaim_cycle(&self) -> anyhow::Result<()> {
        let cfg = self.state.config.read().await.clone();
        let managed = self.assemble_all().await;
        let w = cfg.prefs.weights();
        let dls = self.state.downloaders.read().await.clone();
        let available = if let Some(d) = dls.first() {
            d.free_space(None).await.ok().flatten().unwrap_or(0)
        } else {
            0
        };
        let need = compute_need_bytes(cfg.prefs.reclaim_timing, available, cfg.prefs.reserve_bytes, cfg.prefs.buffer_bytes);

        let ranked = scoring::rank_candidates(&managed, &w, cfg.prefs.allow_break_hnr);
        let to_delete: std::collections::HashSet<usize> = if need > 0 {
            scoring::select_for_space(&managed, &ranked, need, cfg.prefs.eviction, &w)
                .into_iter()
                .collect()
        } else {
            Default::default()
        };

        let preview = build_preview(&managed, &ranked, &to_delete, &w);

        // dry-run：仅展示与审计；Live 才真删（本会话 prefs 默认 DryRun）。
        if cfg.prefs.reclaim_mode == ReclaimMode::Live {
            let mut freed = 0u64;
            let mut done = 0usize;
            for idx in &to_delete {
                let m = &managed[*idx];
                if let Some(d) = dls.first() {
                    if let Err(e) = d.delete(&m.info_hash, true).await {
                        self.state.log("error", format!("删除失败 {}: {e}", m.name));
                    } else {
                        self.state.log("warn", format!("已回收(真删): {}", m.name));
                        freed += m.size_bytes;
                        done += 1;
                        self.state.notify(
                            Notification::new(NotifKind::TorrentDeleted, crate::util::now_secs())
                                .var("name", &m.name)
                                .var("size_gb", format!("{:.2}", m.size_gb))
                                .var("reason", "空间压力 / 低单位空间收益"),
                        );
                    }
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
            self.state.log(
                "info",
                format!("[dry-run] 若执行将回收 {} 个种子（未真删）", to_delete.len()),
            );
            let names: Vec<String> = to_delete.iter().take(8).map(|i| managed[*i].name.clone()).collect();
            self.state.notify(
                Notification::new(NotifKind::ReclaimPreview, crate::util::now_secs())
                    .var("count", to_delete.len().to_string())
                    .var("names", names.join("、")),
            );
        }

        *self.state.reclaim_preview.write().await = preview;
        Ok(())
    }

    /// 启动调度循环。
    pub fn spawn(self: Arc<Self>) {
        use std::sync::atomic::Ordering;
        let scan = self.clone();
        tokio::spawn(async move {
            loop {
                let secs = scan.state.config.read().await.prefs.scan_interval_secs.max(30);
                scan.state.last_scan_at.store(crate::util::now_secs(), Ordering::Relaxed);
                if let Err(e) = scan.scan_cycle().await {
                    scan.state.log("error", format!("扫描周期出错: {e}"));
                }
                scan.state
                    .next_scan_at
                    .store(crate::util::now_secs() + secs as i64, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_secs(secs)).await;
            }
        });
        let reclaim = self.clone();
        tokio::spawn(async move {
            loop {
                let secs = reclaim.state.config.read().await.prefs.reclaim_interval_secs.max(30);
                reclaim.state.last_reclaim_at.store(crate::util::now_secs(), Ordering::Relaxed);
                if let Err(e) = reclaim.reclaim_cycle().await {
                    reclaim.state.log("error", format!("回收周期出错: {e}"));
                }
                reclaim
                    .state
                    .next_reclaim_at
                    .store(crate::util::now_secs() + secs as i64, Ordering::Relaxed);
                tokio::time::sleep(Duration::from_secs(secs)).await;
            }
        });
    }
}

/// 计算需腾出的字节数（spec §19.1）。
pub fn compute_need_bytes(
    timing: ReclaimTiming,
    available: u64,
    reserve: u64,
    buffer: u64,
) -> u64 {
    let target_free = match timing {
        ReclaimTiming::OnPressure | ReclaimTiming::ReplaceOnBetter => reserve,
        ReclaimTiming::EagerBuffer => reserve.saturating_add(buffer),
    };
    target_free.saturating_sub(available)
}

fn build_preview(
    managed: &[ManagedView],
    ranked: &[usize],
    to_delete: &std::collections::HashSet<usize>,
    w: &ScoringWeights,
) -> Vec<ReclaimItem> {
    ranked
        .iter()
        .take(20)
        .map(|&i| {
            let m = &managed[i];
            ReclaimItem {
                info_hash: m.info_hash.clone(),
                name: m.name.clone(),
                size_bytes: m.size_bytes,
                value: scoring::value(m, w),
                value_per_gb: scoring::value_per_gb(m, w),
                reason: if to_delete.contains(&i) {
                    "空间压力 / 低单位空间收益".into()
                } else {
                    "候选（当前无空间压力）".into()
                },
                would_delete: to_delete.contains(&i),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_073_741_824;

    #[test]
    fn need_on_pressure() {
        // available 5G, reserve 10G -> need 5G
        assert_eq!(
            compute_need_bytes(ReclaimTiming::OnPressure, 5 * GB, 10 * GB, 0),
            5 * GB
        );
        // 充足空间 -> 0
        assert_eq!(
            compute_need_bytes(ReclaimTiming::OnPressure, 100 * GB, 10 * GB, 0),
            0
        );
    }

    #[test]
    fn need_eager_buffer_adds_buffer() {
        // available 15G, reserve 10G, buffer 20G -> target 30G -> need 15G
        assert_eq!(
            compute_need_bytes(ReclaimTiming::EagerBuffer, 15 * GB, 10 * GB, 20 * GB),
            15 * GB
        );
    }
}
