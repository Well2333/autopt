//! 编排（v2 以账号为中心）：每账号按 cron 触发 scan/monitor/reclaim；
//! 账号内多下载器加权分配；安全引擎贯穿（spec 2026-06-27）。无状态不变。

pub mod alloc;
pub mod assemble;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use autopt_core::model::{tags, DownloadSource, ManagedView, TorrentView};
use autopt_core::relative_admission;
use autopt_core::scoring;
use autopt_downloader::{AddOpts, DlTorrent, Downloader, SpeedInfo, Source};
use autopt_notify::{Notification, NotifKind};
use autopt_site::SearchQuery;
use serde::Serialize;

use crate::config::{AccountConfig, DownloaderConfig, SiteTypeConfig};
use crate::orchestrator::assemble::{assemble, AssembleParams};
use crate::state::AppState;

/// 候选在「添加阶段」的分类（仅添加用，不持久化绑定种子）。
#[derive(Clone, Copy, PartialEq)]
enum CandKind {
    Upload,
    Bonus,
}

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
    /// `dry_run=true` 时只预览（模拟运行测试）：算出会加/会回收什么但不实际执行。
    pub async fn scan_account(&self, account_id: &str, dry_run: bool) -> anyhow::Result<usize> {
        let cfg = self.state.config.read().await.clone();
        let Some(acct) = cfg.account(account_id).cloned() else {
            return Ok(0);
        };
        let Some(st) = cfg.site_type(&acct.kind).cloned() else {
            return Ok(0);
        };
        // 刷上行类用 MaxUpload 权重、刷魔力类用 MaxBonus 权重评分；放置/回收价值用均衡权重。
        let w_up = scoring::Objective::MaxUpload.weights();
        let w_bn = scoring::Objective::MaxBonus.weights();
        let w = scoring::Objective::Balanced.weights();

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
        // 各下载器当前用量（本账号标签内）+ 在管视图（被动回收挑 victim 用）
        let mut dl_used: Vec<u64> = Vec::with_capacity(dl_clients.len());
        let mut dl_views: Vec<Vec<ManagedView>> = Vec::with_capacity(dl_clients.len());
        // 各下载器当前「正在下载」的种子数（含非托管，因带宽是全局共享的）——free 窗口下载估算用。
        let mut dl_active: Vec<usize> = Vec::with_capacity(dl_clients.len());
        // 同站「非托管」（用户自有）做种数：不计空间、绝不触碰，但计入魔力/50 做种上限。
        let tracker_hosts = site.tracker_hosts();
        let mut nonmanaged_seeds = 0usize;
        for (dl_id, client) in &dl_clients {
            let dl_cfg = acct.downloader(dl_id);
            let list = client.list().await.unwrap_or_default();
            let views = if let Some(dc) = dl_cfg {
                assemble::assemble(&list, &acct.kind, &Self::assemble_params(&acct, dc, &st))
            } else {
                vec![]
            };
            nonmanaged_seeds += assemble::nonmanaged_same_site(&list, tracker_hosts).0;
            dl_active.push(list.iter().filter(|t| is_actively_downloading(t)).count());
            for v in &views {
                if !v.torrent_id.is_empty() {
                    existing.insert(v.torrent_id.clone());
                }
            }
            dl_used.push(views.iter().map(|v| v.size_bytes).sum());
            dl_views.push(views);
        }
        // 回收保留规则也保护「被动以旧换新」：命中者不作为换出 victim。
        for views in &mut dl_views {
            apply_retention(views, &acct.retention_rules);
        }

        // 读取各下载器全局速率与限速（自动，不再手填带宽）。读不到则该下载器无带宽门控。
        // 优先用分级缓存里的 speed（含平滑上行 EMA）；缓存冷则当次 speed_info 兜底。
        let sat_frac = cfg.global.refresh.clamped().upload_saturation_pct as f64 / 100.0;
        let mut dl_speed: Vec<Option<SpeedInfo>> = Vec::with_capacity(dl_clients.len());
        let mut dl_up_sat: Vec<Option<bool>> = Vec::with_capacity(dl_clients.len());
        for (dl_id, client) in &dl_clients {
            if let Some(c) = self.state.dl_cache.get(account_id, dl_id).await {
                // 用平滑 EMA 判饱和；限速/下行用缓存的 speed。
                dl_up_sat.push(c.speed.up_limit.map(|_| c.upload_saturated(sat_frac)));
                dl_speed.push(Some(c.speed));
            } else {
                let s = client.speed_info().await.ok().flatten();
                dl_up_sat.push(s.as_ref().and_then(|s| s.up_limit.map(|_| s.upload_saturated(sat_frac))));
                dl_speed.push(s);
            }
        }
        // 上传链路是否已饱和：所有「已设上传限速」的下载器都达阈值（默认 90%，平滑 EMA）。
        // 仅用于挡「刷上行」候选（极高价值破例）；刷魔力候选不受影响。
        let upload_saturated = {
            let known: Vec<bool> = dl_up_sat.iter().flatten().copied().collect();
            !known.is_empty() && known.iter().all(|&s| s)
        };
        if upload_saturated {
            self.state.log(
                "info",
                format!("账号 {} 上传链路已饱和（≥{}% 限速，平滑值）：刷上行候选将被挡（极高价值破例）",
                    acct.id, cfg.global.refresh.clamped().upload_saturation_pct),
            );
        }

        // 账号同站做种总数（托管 + 非托管）；≥50 则基础做种魔力饱和（m-team 50 上限）。
        let managed_seeds: usize = dl_views.iter().map(|v| v.len()).sum();
        let total_seeds = managed_seeds + nonmanaged_seeds;
        let base_saturated = total_seeds >= 50;
        if nonmanaged_seeds > 0 {
            self.state.log(
                "info",
                format!(
                    "账号 {} 同站做种 {}（托管 {} + 非托管 {}）{}",
                    acct.id, total_seeds, managed_seeds, nonmanaged_seeds,
                    if base_saturated { "；已达 50 做种上限，优先官方/高上传种子" } else { "" },
                ),
            );
        }

        // 搜索候选：多拉一些（最新 100），规则粗筛后按「优秀度」评分排序、挑最优的至多 N 个。
        // 默认综合区(normal)；账号开启成人区则额外拉取 adult 区并合并。
        let mut modes: Vec<&str> = vec!["normal"];
        if acct.include_adult(&st) {
            modes.push("adult");
        }
        let mut candidates: Vec<TorrentView> = Vec::new();
        for mode in modes {
            let q = SearchQuery {
                mode: Some(mode.to_string()),
                page: 1,
                page_size: 100,
                ..Default::default()
            };
            match site.search(&q).await {
                Ok(mut c) => {
                    // 输出每个分区返回的候选数，便于排查「成人区是否有种子」等问题。
                    self.state.log(
                        "info",
                        format!("账号 {} {mode} 区搜索返回 {} 个候选", acct.id, c.len()),
                    );
                    candidates.append(&mut c);
                }
                Err(e) => {
                    self.state.log("error", format!("账号 {} {mode} 区搜索失败: {e}", acct.id));
                    if mode == "normal" {
                        return Ok(0); // 综合区失败才中止；成人区失败仅跳过
                    }
                }
            }
        }

        // 顺带把搜索结果的站点数据(seeders/official)写入内存缓存，供回收时算魔力（零额外请求）。
        for c in &candidates {
            self.state
                .dl_cache
                .put_site(
                    account_id,
                    &c.torrent_id,
                    crate::cache::SiteInfo { seeders: c.seeders, leechers: c.leechers, official: c.official },
                )
                .await;
        }

        // 配额：把 max_add 拆成 上行/魔力 两类（滑动条 upload_share）。某档为 0 即禁用该类。
        let (up_quota, bn_quota) = acct.quota_split();
        // 组合反馈式动态准入：候选须**相对当前持仓**够好（魔力能挤进前 50 / 上行超持仓分位），
        // 取代固定阈值。持仓从在管视图派生（含非托管做种数占 50 槽），按严格度调名次/分位/裕度。
        let managed_flat: Vec<ManagedView> = dl_views.iter().flatten().cloned().collect();
        let portfolio = relative_admission::Portfolio::from_views(&managed_flat, nonmanaged_seeds);
        let rel_params = relative_admission::RelParams::derive(
            acct.recommend_strictness,
            &cfg.global.tuning.clamped(),
        );
        // 分类：仅匹配上行→上行；仅匹配魔力→魔力；同时匹配→魔力；都不匹配→不准入。
        // 各类用各自权重评分。（分类仅用于添加阶段，不持久化。）
        let mut rel_rejected = 0usize;
        let mut admitted: Vec<(TorrentView, f64, CandKind)> = candidates
            .into_iter()
            .filter(|c| !existing.contains(&c.torrent_id))
            .filter_map(|c| {
                let v = serde_json::to_value(&c).unwrap_or_default();
                let bn = bn_quota > 0 && acct.bonus_rules.evaluate(&v).matched;
                let up = up_quota > 0 && acct.upload_rules.evaluate(&v).matched;
                let kind = if bn {
                    CandKind::Bonus
                } else if up {
                    CandKind::Upload
                } else {
                    return None;
                };
                let cv = candidate_view(&c);
                // 相对持仓的反馈式门：不够好则不收（冷启动持仓不足时自动旁路）。
                if !relative_admission::admit(&cv, matches!(kind, CandKind::Bonus), &portfolio, &rel_params)
                    .admitted()
                {
                    rel_rejected += 1;
                    return None;
                }
                let w_kind = if matches!(kind, CandKind::Upload) { &w_up } else { &w_bn };
                let score = scoring::candidate_score(&cv, w_kind, base_saturated);
                Some((c, score, kind))
            })
            .collect();
        admitted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let hit = admitted.len();
        if rel_rejected > 0 {
            self.state.log(
                "info",
                format!("账号 {} 组合反馈准入：{} 个候选因不及当前持仓被挡", acct.id, rel_rejected),
            );
        }

        let max_add = acct.max_add_per_cycle as usize;
        // 尝试名单冗余 1.5×（给空间/失败留余地）。
        let try_n = ((max_add as f64 * 1.5).ceil() as usize).max(max_add);
        if hit > 0 {
            self.state.log(
                "info",
                format!(
                    "账号 {} 命中 {} 个（配额 上行 {} / 魔力 {}），按优秀度取前 {} 个尝试",
                    acct.id, hit, up_quota, bn_quota, try_n.min(hit)
                ),
            );
        }

        let mut added = 0usize;
        let mut added_up = 0u32;
        let mut added_bn = 0u32;
        // 突发预留每轮只给最优的那一个高价值新种（候选已按评分降序，故首个用到突发的即最优）。
        let mut burst_used = false;
        // 本轮已加到各下载器的新种数（都在下载，计入 free 窗口下载竞争）。
        let mut added_to: Vec<usize> = vec![0; dl_clients.len()];
        for (c, score, kind) in admitted.into_iter().take(try_n) {
            if added >= max_add {
                break;
            }
            // 该类配额已满 → 跳过该候选（继续看其他类的）。
            match kind {
                CandKind::Upload if added_up >= up_quota => continue,
                CandKind::Bonus if added_bn >= bn_quota => continue,
                _ => {}
            }
            // 刷上行类受上行饱和约束；极高价值种破例。刷魔力类不受上行饱和。
            // 刷魔力类的 50 名额门控：名额已满且本种非官方 → 跳过（官方破例，无 50 上限）。
            if matches!(kind, CandKind::Bonus) && base_saturated && !c.official {
                continue;
            }
            // 上行饱和门控：刷上行候选避开「上行已饱和」的下载器（按权重级联到未饱和者）；
            // 极高价值种破例（无视饱和）；刷魔力候选不受影响。
            let extreme = scoring::upload_potential(&candidate_view(&c)) >= scoring::HIGH_UPLOAD_POTENTIAL;
            let gate_upload = matches!(kind, CandKind::Upload) && !extreme;
            self.state.log(
                "info",
                format!("账号 {} 候选: [{}] {} ({:.2}GiB, 评分 {:.2})", acct.id, c.torrent_id, c.name, c.size_gb, score),
            );
            // 加权选下载器：启用 + （刷上行且非极高价值时）排除上行已饱和的下载器。
            let bindings: Vec<alloc::Binding> = acct
                .downloaders
                .iter()
                .enumerate()
                .filter(|(_, d)| d.enabled)
                .filter(|(_, d)| {
                    if !gate_upload {
                        return true;
                    }
                    let di = idx_of(&dl_clients, &d.id);
                    !dl_up_sat.get(di).copied().flatten().unwrap_or(false)
                })
                .map(|(i, d)| alloc::Binding {
                    index: i,
                    weight: d.weight,
                    used: dl_used.get(idx_of(&dl_clients, &d.id)).copied().unwrap_or(0),
                    capacity_cap: d.capacity_cap,
                })
                .collect();
            // 刷上行候选若所有下载器都上行饱和 → 本候选放弃（级联耗尽）。
            if gate_upload && bindings.is_empty() {
                self.state.log(
                    "info",
                    format!("账号 {} 跳过 {}：所有下载器上行已饱和（极高价值种才破例）", acct.id, c.name),
                );
                continue;
            }

            // 先尝试不超额放下（used+size ≤ cap）；放不下再走被动回收（删更劣旧种以旧换新，
            // 仍以压回 cap 内为目标）；若旧种都未达 H&R 无法回收，则**仅对上传潜力非常高的**
            // 新种动用「额外缓存容量」先收下（之后回收继续清理至 cap 内）。普通种宁可不收，
            // 不浪费稀缺的突发空间。
            // 允许放置/回收的下载器集合 = 上面 bindings 的下标（刷上行已排除饱和者）。
            let allowed: HashSet<usize> = bindings.iter().map(|b| b.index).collect();
            let (pick, victims): (usize, Vec<ManagedView>) = match alloc::select(&bindings, c.size_bytes) {
                Some(i) => (i, vec![]),
                None => match try_passive_evict(&c, &acct, &dl_clients, &dl_used, &dl_views, &w, &allowed) {
                    Some(plan) => plan,
                    None => {
                        let up_pot = scoring::upload_potential(&candidate_view(&c));
                        if up_pot < scoring::HIGH_UPLOAD_POTENTIAL {
                            self.state.log(
                                "info",
                                format!("账号 {} 不收 {}：常规空间满且旧种未达 H&R，而其上传潜力 {:.2} 未达高潜力门槛 {:.2}，不动用额外缓存", acct.id, c.name, up_pot, scoring::HIGH_UPLOAD_POTENTIAL),
                            );
                            continue;
                        }
                        if !burst_used {
                            if let Some(plan) = try_burst_evict(&c, &acct, &dl_clients, &dl_used, &dl_views, &w, &allowed) {
                                burst_used = true;
                                self.state.log(
                                    "info",
                                    format!("账号 {} 借用额外缓存容量收下高上传潜力新种 {}（潜力 {:.2}，常规空间满、旧种未达 H&R）", acct.id, c.name, up_pot),
                                );
                                plan
                            } else {
                                continue;
                            }
                        } else {
                            continue;
                        }
                    }
                },
            };
            let dl_cfg = &acct.downloaders[pick];
            let Some((_, client)) = dl_clients.iter().find(|(id, _)| id == &dl_cfg.id) else {
                continue;
            };
            let di = idx_of(&dl_clients, &dl_cfg.id);

            // —— 下载带宽门控：free 种子须有较大把握在剩余 free 时间内下完，否则跳过 ——
            // （避免下到一半 free 过期、已下部分被计入下载量而浪费）。
            if c.is_free && c.free_remaining_secs > 0 {
                if let Some(Some(si)) = dl_speed.get(di) {
                    if let Some(dl_limit) = si.dl_limit {
                        // 竞争数 = 该下载器「当前在下 + 本轮已加」的种子（带宽全局共享）。
                        let competitors = dl_active.get(di).copied().unwrap_or(0) + added_to[di];
                        if !free_window_fits(c.size_bytes, dl_limit, c.free_remaining_secs, competitors) {
                            self.state.log(
                                "info",
                                format!(
                                    "账号 {} 跳过 {}（{:.1}GiB）：下载带宽不足以在剩余 free {:.1}h 内下完（限速 {:.1} MB/s、同时在下 {} 个），避免浪费下载量",
                                    acct.id, c.name, c.size_gb, c.free_remaining_secs as f64 / 3600.0,
                                    dl_limit as f64 / 1_048_576.0, competitors
                                ),
                            );
                            continue;
                        }
                    }
                }
            }

            // —— 被动回收：先腾位（dry_run 仅预览、不发通知）——
            if !victims.is_empty() {
                let freed: u64 = victims.iter().map(|v| v.size_bytes).sum();
                if dry_run {
                    self.state.log(
                        "info",
                        format!(
                            "[模拟] 账号 {} 被动回收：为换入 {} 将删 {} 个旧种（腾 {:.2}GiB）",
                            acct.id, c.name, victims.len(), freed as f64 / 1_073_741_824.0
                        ),
                    );
                } else {
                    for v in &victims {
                        if let Err(e) = client.delete(&v.info_hash, true).await {
                            self.state.log("error", format!("被动回收删除失败 {}: {e}", v.name));
                        } else {
                            self.state.log("warn", format!("已被动回收(真删) {}", v.name));
                            let _ = self
                                .state
                                .store
                                .append_audit(crate::util::now_secs(), "delete", &format!("{}:{}:{}", acct.id, dl_cfg.id, v.torrent_id))
                                .await;
                        }
                    }
                    self.state.notify(
                        Notification::new(NotifKind::ReclaimExecuted, crate::util::now_secs())
                            .var("count", victims.len().to_string())
                            .var("freed_gb", format!("{:.2}", freed as f64 / 1_073_741_824.0)),
                    );
                }
                // 本地投影：扣掉被删容量
                if let Some(u) = dl_used.get_mut(di) {
                    *u = u.saturating_sub(freed);
                }
                let vics: HashSet<&str> = victims.iter().map(|v| v.info_hash.as_str()).collect();
                if let Some(views) = dl_views.get_mut(di) {
                    views.retain(|v| !vics.contains(v.info_hash.as_str()));
                }
            }

            // —— 加种（dry_run 仅预览）——
            if dry_run {
                self.state.log(
                    "info",
                    format!("[模拟] 账号 {} 将加种 [{}] {} @ {}", acct.id, c.torrent_id, c.name, dl_cfg.id),
                );
                added += 1;
                if matches!(kind, CandKind::Upload) { added_up += 1; } else { added_bn += 1; }
                added_to[di] += 1;
                if let Some(u) = dl_used.get_mut(di) {
                    *u += c.size_bytes;
                }
            } else {
                // 有限期 free → 记下到期时刻供观察监控；非 free / 永久 free 不记。
                let free_until = if c.is_free && c.free_remaining_secs > 0 {
                    Some(crate::util::now_secs() + c.free_remaining_secs)
                } else {
                    None
                };
                match self.download_one(site.as_ref(), &c.torrent_id, &acct, dl_cfg, client.as_ref(), free_until).await {
                    Ok(_) => {
                        added += 1;
                        if matches!(kind, CandKind::Upload) { added_up += 1; } else { added_bn += 1; }
                        added_to[di] += 1;
                        if let Some(u) = dl_used.get_mut(di) {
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
        }
        // 模拟运行(dry_run)是 UI 测试，不发任何通知；仅真实扫描才推送结果。
        if hit > 0 && !dry_run {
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
        free_until: Option<i64>,
    ) -> anyhow::Result<()> {
        let src = match site.gen_download(torrent_id).await? {
            DownloadSource::Url(u) => Source::Url(u),
            DownloadSource::Bytes(b) => Source::Bytes(b),
        };
        let mut tag_list =
            vec![tags::ROOT.to_string(), tags::site(&acct.kind), acct.tag(), tags::tid(torrent_id)];
        // 有限期 free 的种子打 free_until 标签，供观察监控判断到期（无限期/非 free 不打）。
        if let Some(ts) = free_until {
            tag_list.push(tags::free_until(ts));
        }
        let opts = AddOpts {
            save_path: dl.save_path.clone(),
            category: dl.category.clone(),
            tags: tag_list,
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

    /// 回收一个账号（按下载器执行主动回收）。`dry_run=true` 只预览不实删。
    pub async fn reclaim_account(&self, account_id: &str, dry_run: bool) -> anyhow::Result<()> {
        let cfg = self.state.config.read().await.clone();
        let Some(acct) = cfg.account(account_id).cloned() else {
            return Ok(());
        };
        let Some(st) = cfg.site_type(&acct.kind).cloned() else {
            return Ok(());
        };
        // 回收用双维度实时价值 + 双排行（不参与偏好）。某档归 0 则禁用对应维度。
        let use_upload = acct.upload_share() > 0;
        let use_bonus = acct.upload_share() < 100;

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
            // 主动回收：仅对显式开启者执行定时维持预留的回收
            if !dl.does_active_reclaim() {
                continue;
            }
            let mut managed = self.assemble_dl(client.as_ref(), &acct, dl, &st).await;
            // 用站点缓存补全 seeders/leechers/official（下载器不提供），让魔力价值算准。
            for m in &mut managed {
                if let Some(si) = self.state.dl_cache.get_site(account_id, &m.torrent_id).await {
                    m.seeders = si.seeders;
                    m.leechers = si.leechers;
                    m.official = si.official;
                }
            }
            // 回收保留规则：命中者标记受保护、不被回收。
            apply_retention(&mut managed, &acct.retention_rules);
            // 托管总量 vs 容量上限：超出部分即需回收（仅统计 autopt 托管种子，非托管不计）。
            let managed_used: u64 = managed.iter().map(|m| m.size_bytes).sum();
            let need = compute_need_bytes(dl, managed_used);
            // 双排行选删：keep_rank=min(上行名次, 魔力名次)，二者皆低者先删。
            let del_order = scoring::select_reclaim(&managed, need, acct.allow_break_hnr, use_upload, use_bonus);
            let to_delete: HashSet<usize> = del_order.iter().copied().collect();

            // dry-run 预览：待删的在前，其余按「保留分」高的展示；最多 20 条。
            let mut shown: Vec<usize> = del_order.clone();
            for i in 0..managed.len() {
                if !to_delete.contains(&i) {
                    shown.push(i);
                }
            }
            for &i in shown.iter().take(20) {
                let m = &managed[i];
                let uv = scoring::upload_value(m);
                let bv = scoring::bonus_value(m);
                preview.push(ReclaimItem {
                    account_id: acct.id.clone(),
                    downloader_id: dl_id.clone(),
                    info_hash: m.info_hash.clone(),
                    name: m.name.clone(),
                    size_bytes: m.size_bytes,
                    value_per_gb: uv.max(bv), // 保留分（任一维度高即被保护）
                    reason: if to_delete.contains(&i) {
                        format!("二者皆低待删（上行 {:.2} / 魔力 {:.2}）", uv, bv)
                    } else {
                        format!("保留（上行 {:.2} / 魔力 {:.2}）", uv, bv)
                    },
                    would_delete: to_delete.contains(&i),
                });
            }

            if !dry_run {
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
                        let _ = self
                            .state
                            .store
                            .append_audit(crate::util::now_secs(), "delete", &format!("{}:{}:{}", acct.id, dl_id, m.torrent_id))
                            .await;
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
            }
            // dry_run 是 UI 预览：结果写入 reclaim_preview 供前端展示，不发任何通知。
        }
        *self.state.reclaim_preview.write().await = preview;
        Ok(())
    }

    /// 观察监控（绑定 monitor_cron，与其他下载器定时刷新共用 ticker）：处理有限期 free 的
    /// 在下载种子。**仅查下载器进度 + 本地推算到期，不拉站点；无需单独的观察列表，
    /// 仅凭种子上的 free_until 标签即可**。
    /// - 已下完 → 去 free_until 标签（不再观察）。
    /// - free **临近结束**仍未下完 → 停止下载(限速≈0)、保留上传、去标签，之后按常规种子对待。
    /// - 仍在 free 期且在下载 → 继续观察，无动作。
    ///
    /// 「临近结束」= 距到期 ≤ MONITOR_GRACE（留出余量，确保在 free 真正结束前就停下，
    /// 不再下载非 free 的字节、避免浪费下载量）。
    pub async fn monitor_account(&self, account_id: &str) -> anyhow::Result<()> {
        /// 提前停下载的余量（秒）：须 ≥ 监控周期，确保到期前必停。默认监控每分钟，留 2 分钟。
        const MONITOR_GRACE: i64 = 120;
        let now = crate::util::now_secs();
        let dl_clients: Vec<(String, Arc<dyn Downloader>)> = {
            let accounts = self.state.accounts.read().await;
            let Some(rt) = accounts.iter().find(|a| a.id == account_id) else {
                return Ok(());
            };
            rt.downloaders.iter().map(|d| (d.id.clone(), d.client.clone())).collect()
        };
        for (_dl_id, client) in &dl_clients {
            let list = client.list().await.unwrap_or_default();
            for t in &list {
                if !t.tags.iter().any(|x| x == tags::ROOT) {
                    continue;
                }
                let Some(free_until) = tags::parse_free_until(&t.tags) else {
                    continue;
                };
                let tag = tags::free_until(free_until);
                if t.progress >= 1.0 {
                    // 已下完：不再需要观察。
                    let _ = client.remove_tags(std::slice::from_ref(&t.hash), &[tag]).await;
                } else if now >= free_until - MONITOR_GRACE {
                    // free 临近结束仍未下完：停下载、留上传，按常规对待。
                    self.state.log(
                        "warn",
                        format!(
                            "账号 {} 观察：{}（已下 {:.0}%）free 临近结束仍未下完，停止下载、保留上传",
                            account_id, t.name, t.progress * 100.0
                        ),
                    );
                    if let Err(e) = client.set_download_limit(&t.hash, 1).await {
                        self.state.log("error", format!("停下载失败 {}: {e}", t.name));
                    }
                    let _ = client.remove_tags(std::slice::from_ref(&t.hash), &[tag]).await;
                }
                // 否则：仍在 free 期、继续下载，保持观察（无动作）。
            }
        }
        Ok(())
    }

    /// 调度：单 ticker 每 5s 检查各账号各 cron 是否到点。
    /// （5s 而非 30s：cron 到点后能很快触发并刷新 `next`，避免仪表盘倒计时归零后长时间停在「即将运行」。）
    pub fn spawn(self: Arc<Self>) {
        tokio::spawn(async move {
            loop {
                self.tick().await;
                tokio::time::sleep(Duration::from_secs(5)).await;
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
                ("monitor", acct.monitor_cron(st).to_string()),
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
                        if let Err(e) = self.scan_account(&acct.id, false).await {
                            self.state.log("error", format!("账号 {} 扫描出错: {e}", acct.id));
                        }
                    } else if job == "monitor" {
                        if let Err(e) = self.monitor_account(&acct.id).await {
                            self.state.log("error", format!("账号 {} 观察监控出错: {e}", acct.id));
                        }
                    } else if let Err(e) = self.reclaim_account(&acct.id, false).await {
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

/// 应用「回收保留规则」：命中保留规则的在管种子标记为受保护，回收（含被动以旧换新）时不删。
fn apply_retention(views: &mut [ManagedView], retention: &autopt_core::rules::RuleSet) {
    if retention.rules.is_empty() {
        return;
    }
    for m in views.iter_mut() {
        if !m.protected {
            let v = serde_json::to_value(&*m).unwrap_or_default();
            if retention.evaluate(&v).matched {
                m.protected = true;
            }
        }
    }
}

/// 下一次应触发 free 到期监控的延迟秒数（纯逻辑，可单测）。P0 事件驱动定时器用：
/// 取所有「未到期」free_until 中最早的 `free_until − grace`，相对 `now` 的延迟（不为负）。
/// 无未到期 free 种 → None（不设定时器）。已过 grace 的 → 0（立即触发）。
/// 接线（P0.3：用此延迟 arm tokio 定时器触发 monitor）待用户确认 timer-before-lock 后落地。
#[allow(dead_code)]
fn next_free_deadline(free_untils: &[i64], now: i64, grace: i64) -> Option<i64> {
    free_untils
        .iter()
        .filter(|&&t| t > now) // 已到期的交给 monitor 常规清理，不计
        .map(|&t| (t - grace - now).max(0))
        .min()
}

/// 该种子是否正在占用下载带宽（未完成且非暂停/停止）。用于 free 窗口下载竞争估算。
fn is_actively_downloading(t: &DlTorrent) -> bool {
    if t.progress >= 1.0 {
        return false;
    }
    let s = t.state.to_ascii_lowercase();
    !(s.contains("paus") || s.contains("stop") || s.contains("error") || s.contains("queued"))
}

/// free 窗口下载可行性（纯逻辑，可单测）：悲观假设下载带宽在 `competitors+1` 个种子间均分、
/// 整个窗口都在竞争，留 30% 安全余量。返回 true=有较大把握下完。
/// `dl_limit_bps`=0 视为「未限速/未知」→ 不约束（返回 true）。
fn free_window_fits(size_bytes: u64, dl_limit_bps: u64, free_secs: i64, competitors: usize) -> bool {
    if dl_limit_bps == 0 || free_secs <= 0 {
        return true;
    }
    let budget =
        (dl_limit_bps as u128) * (free_secs as u128) * 7 / 10 / (competitors as u128 + 1);
    size_bytes as u128 <= budget
}

/// 计算某下载器需腾出的字节数：托管总量超出 `capacity_cap` 的部分（回收的目标是压回 cap 以内）。
/// 无 cap 则不主动回收。
pub fn compute_need_bytes(dl: &DownloaderConfig, managed_used: u64) -> u64 {
    match dl.capacity_cap {
        Some(cap) => managed_used.saturating_sub(cap),
        None => 0,
    }
}

/// 把搜索候选近似成 ManagedView，用于按同一评分体系算其「单位空间收益」。
/// 仅填评分关心的字段（size/seeders/leechers/discount/free），其余取中性默认。
fn candidate_view(c: &TorrentView) -> ManagedView {
    ManagedView {
        site_id: c.site_id.clone(),
        torrent_id: c.torrent_id.clone(),
        info_hash: String::new(),
        name: c.name.clone(),
        size_bytes: c.size_bytes,
        size_gb: c.size_gb,
        save_path: String::new(),
        state: String::new(),
        uploaded_bytes: 0,
        ratio: 0.0,
        upload_speed: 0,
        seeding_secs: 0,
        idle_secs: 0,
        min_seed_secs: 0,
        target_ratio: 0.0,
        hnr_satisfied: true,
        protected: false,
        discount: c.discount.clone(),
        is_free: c.is_free,
        free_remaining_secs: c.free_remaining_secs,
        seeders: c.seeders,
        leechers: c.leechers,
        upload_per_gb: 0.0,
        official: c.official,
        site_extra: Default::default(),
    }
}

/// 一个候选下载器的回收规划快照（纯逻辑入参）。
pub struct EvictCand<'a> {
    /// account.downloaders 下标。
    pub idx: usize,
    pub cap: u64,
    /// 额外缓存容量：仅 `allow_buffer=true`（突发收种）时可借用，把上限抬到 cap+extra_buffer。
    pub extra_buffer: u64,
    pub used: u64,
    pub weight: f64,
    pub views: &'a [ManagedView],
}

/// 回收放置规划（纯逻辑，可单测）：在各候选下载器里挑「单位空间收益严格低于候选」的旧种，
/// 按收益升序删除，目标始终是把 `used' + size` 压回 `cap` 以内。
/// - `allow_buffer=false`（被动以旧换新）：必须删到 `used' + size ≤ cap`，否则该下载器不可行。
/// - `allow_buffer=true`（突发收下高价值新种）：删尽所有更劣旧种后，剩余超出部分可借用
///   额外缓存容量，只要 `used' + size ≤ cap + extra_buffer` 即可行（之后回收继续清理至 cap 内）。
///
/// 多个可行下载器选 `weight − 腾位后填充率` 最大者。返回 (downloaders 下标, 待删 victim 视图)。
pub fn plan_placement(
    cands: &[EvictCand],
    c_size: u64,
    c_val: f64,
    allow_break_hnr: bool,
    w: &scoring::ScoringWeights,
    allow_buffer: bool,
) -> Option<(usize, Vec<ManagedView>)> {
    let mut best: Option<(usize, Vec<ManagedView>, f64)> = None; // (idx, victims, score)
    for cand in cands {
        let ceiling = if allow_buffer { cand.cap.saturating_add(cand.extra_buffer) } else { cand.cap };
        // 压回 cap 内需腾出的字节（始终以 cap 为删种目标，缓存容量仅兜底超出量）。
        let deficit_to_cap = cand.used.saturating_add(c_size).saturating_sub(cand.cap);
        if deficit_to_cap == 0 {
            continue; // 不超 cap 的情形已由 alloc::select 处理
        }
        // victim：可回收 + 单位收益严格低于新种，按收益升序
        let mut vics: Vec<&ManagedView> = cand
            .views
            .iter()
            .filter(|v| scoring::reclaim_eligible(v, allow_break_hnr) && scoring::value_per_gb(v, w) < c_val)
            .collect();
        vics.sort_by(|a, b| {
            scoring::value_per_gb(a, w)
                .partial_cmp(&scoring::value_per_gb(b, w))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let mut freed = 0u64;
        let mut victims: Vec<ManagedView> = vec![];
        for v in vics {
            if freed >= deficit_to_cap {
                break; // 已能压回 cap 内，无需再删
            }
            freed += v.size_bytes;
            victims.push(v.clone());
        }
        let used_after = cand.used.saturating_sub(freed);
        // 可行性：删完更劣旧种后，used'+size 须落在上限内（被动=cap；突发=cap+缓存）。
        if used_after.saturating_add(c_size) > ceiling {
            continue;
        }
        let fill = if cand.cap > 0 { used_after as f64 / cand.cap as f64 } else { 0.0 };
        let score = cand.weight - fill;
        if best.as_ref().map(|(_, _, s)| score > *s).unwrap_or(true) {
            best = Some((cand.idx, victims, score));
        }
    }
    best.map(|(i, victims, _)| (i, victims))
}

/// 从运行态拼出候选下载器快照。
fn evict_cands<'a>(
    acct: &AccountConfig,
    dl_clients: &[(String, Arc<dyn Downloader>)],
    dl_used: &[u64],
    dl_views: &'a [Vec<ManagedView>],
    allowed: &HashSet<usize>,
) -> Vec<EvictCand<'a>> {
    acct.downloaders
        .iter()
        .enumerate()
        .filter(|(i, d)| allowed.contains(i) && d.enabled && d.does_passive_reclaim() && d.capacity_cap.is_some())
        .map(|(i, d)| {
            let di = idx_of(dl_clients, &d.id);
            EvictCand {
                idx: i,
                cap: d.capacity_cap.unwrap_or(0),
                extra_buffer: d.extra_buffer_bytes,
                used: dl_used.get(di).copied().unwrap_or(0),
                weight: d.weight,
                views: dl_views.get(di).map(|v| v.as_slice()).unwrap_or(&[]),
            }
        })
        .collect()
}

/// 被动以旧换新：删更劣旧种把 used+size 压回 cap 内，腾不够则放弃（不超额）。
fn try_passive_evict(
    c: &TorrentView,
    acct: &AccountConfig,
    dl_clients: &[(String, Arc<dyn Downloader>)],
    dl_used: &[u64],
    dl_views: &[Vec<ManagedView>],
    w: &scoring::ScoringWeights,
    allowed: &HashSet<usize>,
) -> Option<(usize, Vec<ManagedView>)> {
    let c_val = scoring::value_per_gb(&candidate_view(c), w);
    let cands = evict_cands(acct, dl_clients, dl_used, dl_views, allowed);
    plan_placement(&cands, c.size_bytes, c_val, acct.allow_break_hnr, w, false)
}

/// 突发收种：删尽更劣旧种后仍超 cap 的部分借用额外缓存容量（每轮仅给最优的那一个新种）。
fn try_burst_evict(
    c: &TorrentView,
    acct: &AccountConfig,
    dl_clients: &[(String, Arc<dyn Downloader>)],
    dl_used: &[u64],
    dl_views: &[Vec<ManagedView>],
    w: &scoring::ScoringWeights,
    allowed: &HashSet<usize>,
) -> Option<(usize, Vec<ManagedView>)> {
    let c_val = scoring::value_per_gb(&candidate_view(c), w);
    let cands = evict_cands(acct, dl_clients, dl_used, dl_views, allowed);
    plan_placement(&cands, c.size_bytes, c_val, acct.allow_break_hnr, w, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use autopt_core::scope::ManagementScope;

    fn dl(cap: Option<u64>) -> DownloaderConfig {
        DownloaderConfig {
            id: "d".into(),
            kind: "qbittorrent".into(),
            url: String::new(),
            username: String::new(),
            password_enc: String::new(),
            capacity_cap: cap,
            save_path: None,
            category: None,
            management_scope: ManagementScope::default(),
            weight: 1.0,
            extra_buffer_bytes: 0,
            reclaim_strategy: crate::config::ReclaimStrategy::Passive,
            paused_on_add: true,
            enabled: true,
        }
    }

    const GB: u64 = 1_073_741_824;

    #[test]
    fn need_bytes() {
        // 托管总量超出 cap 的部分即需回收；不超则 0；无 cap 不回收。
        assert_eq!(compute_need_bytes(&dl(Some(100 * GB)), 130 * GB), 30 * GB);
        assert_eq!(compute_need_bytes(&dl(Some(100 * GB)), 80 * GB), 0);
        assert_eq!(compute_need_bytes(&dl(None), 999 * GB), 0);
    }

    #[test]
    fn free_window_unlimited_or_unknown_never_blocks() {
        // 限速 0（未知/未限速）→ 不约束；free 时长 0/负 → 不约束。
        assert!(free_window_fits(100 * GB, 0, 3600, 0));
        assert!(free_window_fits(100 * GB, 10_000_000, 0, 0));
    }

    #[test]
    fn free_window_blocks_when_too_big_for_window() {
        // 10 MiB/s 限速、剩余 free 1h、独占：预算 = 10Mi×3600×0.7 ≈ 25.2 GiB。
        let limit = 10 * 1024 * 1024; // 10 MiB/s
        assert!(free_window_fits(20 * GB, limit, 3600, 0)); // 20 < 25.2 → 可下完
        assert!(!free_window_fits(30 * GB, limit, 3600, 0)); // 30 > 25.2 → 跳过
    }

    #[test]
    fn next_free_deadline_empty_is_none() {
        assert_eq!(next_free_deadline(&[], 1000, 120), None);
    }

    #[test]
    fn next_free_deadline_picks_earliest() {
        let now = 1000;
        // 触发时刻 = free_until − grace；取最早的延迟。500 那个最早：(1000+500)−120−1000 = 380。
        assert_eq!(next_free_deadline(&[now + 1000, now + 500, now + 3000], now, 120), Some(380));
    }

    #[test]
    fn next_free_deadline_past_grace_is_zero() {
        let now = 1000;
        // free_until 在 grace 窗口内（now+60，grace 120）→ 触发时刻已过 → 立即(0)，不返回负。
        assert_eq!(next_free_deadline(&[now + 60], now, 120), Some(0));
    }

    #[test]
    fn next_free_deadline_ignores_expired() {
        let now = 1000;
        // 已到期(≤now)的不计；只剩 now+500 → 380。
        assert_eq!(next_free_deadline(&[now - 10, now, now + 500], now, 120), Some(380));
        // 全部已到期 → None。
        assert_eq!(next_free_deadline(&[now - 100, now - 5], now, 120), None);
    }

    #[test]
    fn free_window_concurrency_shrinks_budget() {
        // 同样 limit/窗口，竞争者越多每个种子分到越少 → 同一体积从可行变不可行。
        let limit = 10 * 1024 * 1024;
        assert!(free_window_fits(20 * GB, limit, 3600, 0)); // 独占可行
        assert!(!free_window_fits(20 * GB, limit, 3600, 3)); // 4 个均分 → 预算约 6.3GiB → 跳过
    }

    #[test]
    fn actively_downloading_excludes_paused_and_complete() {
        let mk = |progress: f64, state: &str| DlTorrent {
            progress,
            state: state.into(),
            ..Default::default()
        };
        assert!(is_actively_downloading(&mk(0.5, "downloading")));
        assert!(!is_actively_downloading(&mk(1.0, "seeding"))); // 已完成
        assert!(!is_actively_downloading(&mk(0.5, "pausedDL"))); // 暂停不占带宽
        assert!(!is_actively_downloading(&mk(0.5, "queuedDL"))); // 排队中暂不占
    }

    // ---- 回收放置规划 plan_placement ----

    fn mview(name: &str, size_gb: f64, seeders: u64, protected: bool) -> ManagedView {
        ManagedView {
            site_id: "mteam".into(),
            torrent_id: name.into(),
            info_hash: name.into(),
            name: name.into(),
            size_bytes: (size_gb * GB as f64) as u64,
            size_gb,
            save_path: String::new(),
            state: "seeding".into(),
            uploaded_bytes: 0,
            ratio: 1.0,
            upload_speed: 0,
            seeding_secs: 0,
            idle_secs: 0,
            min_seed_secs: 0,
            target_ratio: 0.0,
            hnr_satisfied: true,
            protected,
            discount: autopt_core::model::Discount::Normal,
            is_free: false,
            free_remaining_secs: 0,
            seeders,
            leechers: 1,
            upload_per_gb: 0.0,
            official: false,
            site_extra: Default::default(),
        }
    }

    fn weights() -> scoring::ScoringWeights {
        scoring::Objective::default().weights()
    }

    fn cand(used_gb: u64, cap_gb: u64, extra_gb: u64, views: &[ManagedView]) -> EvictCand<'_> {
        EvictCand {
            idx: 0,
            cap: cap_gb * GB,
            extra_buffer: extra_gb * GB,
            used: used_gb * GB,
            weight: 1.0,
            views,
        }
    }

    #[test]
    fn passive_evicts_enough_lower_value() {
        let w = weights();
        let views = vec![mview("a", 6.0, 100, false), mview("b", 6.0, 100, false)];
        let cands = vec![cand(100, 100, 0, &views)];
        // 缺口到 cap = 100+10-100 = 10GB；c_val 极大 → 旧种都更劣
        let (idx, victims) = plan_placement(&cands, 10 * GB, 1e9, false, &w, false).expect("应可腾位");
        assert_eq!(idx, 0);
        assert_eq!(victims.len(), 2); // 两个 6GB 凑够 10GB
    }

    #[test]
    fn passive_guard_blocks_when_new_not_better() {
        let w = weights();
        let views = vec![mview("a", 6.0, 100, false)];
        let cands = vec![cand(100, 100, 0, &views)];
        // c_val = 0 → 没有「严格更劣」的旧种可换 → 不换（防抖动护栏）
        assert!(plan_placement(&cands, 10 * GB, 0.0, false, &w, false).is_none());
    }

    #[test]
    fn passive_none_when_cannot_free_enough() {
        let w = weights();
        let views = vec![mview("a", 3.0, 100, false)]; // 仅 3GB 可腾，不够压回 cap
        let cands = vec![cand(100, 100, 0, &views)];
        assert!(plan_placement(&cands, 10 * GB, 1e9, false, &w, false).is_none());
    }

    #[test]
    fn passive_skips_protected_victims() {
        let w = weights();
        let views = vec![mview("a", 20.0, 100, true)]; // 够大但受保护
        let cands = vec![cand(100, 100, 0, &views)];
        assert!(plan_placement(&cands, 10 * GB, 1e9, false, &w, false).is_none());
    }

    #[test]
    fn burst_uses_extra_buffer_when_no_evictable() {
        let w = weights();
        // 用户场景：950G 已用、cap 1000G、额外缓存 300G，250G 突发新种；旧种都未达 H&R（不可回收）。
        let mut locked = mview("old", 800.0, 100, false);
        locked.hnr_satisfied = false; // 未达 H&R → reclaim_eligible=false
        let views = vec![locked];
        let cands = vec![cand(950, 1000, 300, &views)];
        // 被动（不超额）：腾不出、压不回 cap → None
        assert!(plan_placement(&cands, 250 * GB, 1e9, false, &w, false).is_none());
        // 突发（借缓存）：950+250=1200 ≤ 1000+300 → 可收下，且无可删 victim
        let (idx, victims) = plan_placement(&cands, 250 * GB, 1e9, false, &w, true).expect("应借缓存收下");
        assert_eq!(idx, 0);
        assert!(victims.is_empty());
    }

    #[test]
    fn burst_still_deletes_what_it_can_first() {
        let w = weights();
        // 950G 已用、cap 1000、额外 300；其中 100G 是可回收的低价值旧种。250G 突发新种。
        // 应先删那 100G（压向 cap），再借缓存兜剩余：850+250=1100 ≤ 1300。
        let evictable = mview("cheap", 100.0, 100, false); // hnr_satisfied=true 默认 → 可回收
        let views = vec![evictable];
        let cands = vec![cand(950, 1000, 300, &views)];
        let (idx, victims) = plan_placement(&cands, 250 * GB, 1e9, false, &w, true).expect("应可收下");
        assert_eq!(idx, 0);
        assert_eq!(victims.len(), 1); // 删掉那 100G 低价值旧种
    }
}
