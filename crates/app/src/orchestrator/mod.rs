//! 编排（v2 以账号为中心）：每账号按 cron 触发 scan/monitor/reclaim；
//! 账号内多下载器加权分配；安全引擎贯穿（spec 2026-06-27）。无状态不变。

pub mod alloc;
pub mod assemble;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use autopt_core::magic::MagicModel;
use autopt_core::model::{tags, DownloadSource, ManagedView, TorrentView};
use autopt_core::relative_admission;
use autopt_core::scoring;
use autopt_downloader::{AddOpts, DlTorrent, Downloader, Source, SpeedInfo};
use autopt_notify::{NotifKind, Notification};
use autopt_site::SearchQuery;
use serde::Serialize;

use crate::config::{AccountConfig, DownloaderConfig, SiteTypeConfig};
use crate::orchestrator::assemble::{assemble, AssembleParams};
use crate::state::AppState;

/// 候选在「添加阶段」的分类（仅添加用，不持久化绑定种子）。
#[derive(Clone, Copy, PartialEq, Debug)]
enum CandKind {
    Upload,
    Bonus,
}

/// 候选路由类别决策(纯逻辑,可单测)：
/// - **限免期(fw_active)官方种**：强制判 Bonus——限免期一切免费、付费门控无关,目标是把官方大种囤进
///   `bonus_only` 的大盘下载器供后续刷魔力。若不强制,官方种命中 upload_rules 会被判 Upload 塞进
///   `prefer_upload` 的下载器,大盘 bonus_only 空留、清出的空间白费。
/// - 否则**上行优先**：能刷上行就按上行(种子按上传价值轮替);其次魔力;两类准入都不过 → None(不收)。
fn classify_kind(fw_active: bool, official: bool, up_ok: bool, bn_ok: bool) -> Option<CandKind> {
    if fw_active && official && bn_ok {
        Some(CandKind::Bonus)
    } else if up_ok {
        Some(CandKind::Upload)
    } else if bn_ok {
        Some(CandKind::Bonus)
    } else {
        None
    }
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

    fn assemble_params(
        acct: &AccountConfig,
        dl: &DownloaderConfig,
        st: &SiteTypeConfig,
        same_site_hashes: std::collections::HashSet<String>,
    ) -> AssembleParams {
        AssembleParams {
            scope: dl.management_scope.clone(),
            min_seed_secs: acct.min_seed_secs(st),
            target_ratio: acct.hnr_target_ratio(st),
            same_site_hashes,
        }
    }

    /// 拼装某账号在某下载器的在管视图（实时）。
    async fn assemble_dl(
        &self,
        client: &dyn Downloader,
        acct: &AccountConfig,
        dl: &DownloaderConfig,
        st: &SiteTypeConfig,
        site: &dyn autopt_site::SiteAdapter,
    ) -> Vec<ManagedView> {
        let list = match client.list().await {
            Ok(l) => l,
            Err(e) => {
                self.state
                    .log("error", format!("列举 {}/{} 失败: {e}", acct.id, dl.id));
                return vec![];
            }
        };
        let idx = self
            .state
            .dl_cache
            .update_tracker_index(&acct.id, &dl.id, &list, site.tracker_hosts())
            .await;
        assemble(
            &list,
            &acct.kind,
            &Self::assemble_params(acct, dl, st, idx.same_site),
            site,
        )
    }

    /// 公开包装：拼装某账号某下载器的在管视图（供 HTTP 层用）。
    pub async fn assemble_dl_pub(
        &self,
        client: &dyn Downloader,
        acct: &AccountConfig,
        dl: &DownloaderConfig,
        st: &SiteTypeConfig,
        site: &dyn autopt_site::SiteAdapter,
    ) -> Vec<ManagedView> {
        self.assemble_dl(client, acct, dl, st, site).await
    }

    /// 给一批种子打账号标签纳管。
    pub async fn adopt(&self, client: &dyn Downloader, hashes: &[String], acct: &AccountConfig) {
        if hashes.is_empty() {
            return;
        }
        // 接管种与扫描自加**一视同仁**（托管即托管，不再区分来源）；dlrate 档由监控核验后补打。
        let tagset = vec![tags::ROOT.to_string(), tags::site(&acct.kind), acct.tag()];
        match client.add_tags(hashes, &tagset).await {
            Ok(_) => {
                self.state.log(
                    "info",
                    format!("账号 {} 接管 {} 个现有种子", acct.id, hashes.len()),
                );
                self.state.notify(
                    Notification::new(NotifKind::Adopted, crate::util::now_secs())
                        .var("downloader", &acct.id)
                        .var("count", hashes.len().to_string()),
                );
            }
            Err(e) => self
                .state
                .log("error", format!("接管失败 {}: {e}", acct.id)),
        }
    }

    /// 手动一键接管账号某下载器的全部未纳管种子。
    pub async fn manual_adopt(
        &self,
        account_id: &str,
        downloader_id: &str,
    ) -> anyhow::Result<usize> {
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
        let idx = self
            .state
            .dl_cache
            .update_tracker_index(account_id, downloader_id, &list, rt.site.tracker_hosts())
            .await;
        let hashes = assemble::manual_adoption(&list, &idx.same_site);
        let n = hashes.len();
        self.adopt(dl.client.as_ref(), &hashes, acct).await;
        Ok(n)
    }

    /// 模拟运行测试（dry-run）并**收集本账号本次扫描的全部决策日志行**，供 WebUI 弹窗展示详情。
    /// 实现：扫描前订阅实时事件流，跑一次 dry-run（不实际加/删），结束后把含本账号的事件抽出返回。
    /// （不改 `scan_account` 本体；其余调用方不受影响。）
    pub async fn scan_account_dry(
        &self,
        account_id: &str,
    ) -> anyhow::Result<(usize, Vec<crate::events::Event>)> {
        use tokio::sync::broadcast::error::TryRecvError;
        let mut rx = self.state.events.subscribe();
        // dry-run 用 Full 深度：用户测试时应看到全量 pass 的完整决策面。
        let added = self
            .scan_account(account_id, true, autopt_core::free_window::ScanDepth::Full)
            .await?;
        let needle = format!("账号 {account_id}");
        let mut report = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(ev) => {
                    if ev.msg.contains(&needle) {
                        report.push(ev);
                    }
                }
                Err(TryRecvError::Lagged(_)) => continue, // 缓冲溢出，跳过丢失段继续收
                Err(_) => break,                          // Empty/Closed → 收完
            }
        }
        Ok((added, report))
    }

    /// 扫描一个账号：搜站点 → 优选规则 → 准入 → 加权选下载器 → 加种。
    /// `dry_run=true` 时只预览（模拟运行测试）：算出会加/会回收什么但不实际执行。
    /// `depth`：扫描深度（浅扫追新高频 / 深挖翻页低频 / 全量）——除搜索 pass 集不同外，
    /// 预筛/准入/预算/放置等全部门共用同一函数体，每轮完整重算，无重复亦无遗漏。
    pub async fn scan_account(
        &self,
        account_id: &str,
        dry_run: bool,
        depth: autopt_core::free_window::ScanDepth,
    ) -> anyhow::Result<usize> {
        let cfg = self.state.config.read().await.clone();
        let Some(acct) = cfg.account(account_id).cloned() else {
            return Ok(0);
        };
        let Some(st) = cfg.site_type(&acct.kind).cloned() else {
            return Ok(0);
        };
        // 取该账号运行态快照
        let (site, dl_clients): (
            Arc<dyn autopt_site::SiteAdapter>,
            Vec<(String, Arc<dyn Downloader>)>,
        ) = {
            let accounts = self.state.accounts.read().await;
            let Some(rt) = accounts.iter().find(|a| a.id == account_id) else {
                return Ok(0);
            };
            (
                rt.site.clone(),
                rt.downloaders
                    .iter()
                    .map(|d| (d.id.clone(), d.client.clone()))
                    .collect(),
            )
        };
        // 站点魔力标定（注入 scoring；m-team 默认与历史一致）。
        let magic = site.magic_model();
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
        // 各下载器当前「正在下载」且**集群有源**（下得动）种子的剩余字节总和（已承诺下载量）——
        // 全局字节预算门控/吞吐饥饿判定用。**无源种（0 做种者、可用度<1）的 remaining 不计入需求**：
        // 它们物理上下不动，是死种检测的事；混入会把「swarm 供给为零」误翻译成「网络下不动」（误报根源）。
        let mut dl_committed: Vec<u64> = Vec::with_capacity(dl_clients.len());
        // 各下载器「无源在途」剩余字节（另计，仅用于告警说明与观测）。
        let mut dl_unsourced: Vec<u64> = Vec::with_capacity(dl_clients.len());
        // 同站「非托管」（用户自有）做种数：不计空间、绝不触碰，但计入魔力/50 做种上限。
        let tracker_hosts = site.tracker_hosts();
        let mut nonmanaged_seeds = 0usize;
        // 付费种保护(规则1/3)：账号级「已在管未下完付费种」剩余下载量之和 + 是否存在「被暂停付费种」。
        // 走**原始 DlTorrent**(含 tags/progress/remaining_bytes；ManagedView 不含这些)。
        let mut managed_paid_remaining = 0u64;
        let mut has_paused_paid = false;
        for (dl_id, client) in &dl_clients {
            let dl_cfg = acct.downloader(dl_id);
            // 列表失败时**绝不**当作空下载器继续——否则容量护栏失效(用量记 0)、可能撑爆磁盘。
            // 整轮放弃本账号扫描(下轮再来)，宁可少加一轮也不在残缺数据上做放置/回收决策。
            let list = match client.list().await {
                Ok(l) => l,
                Err(e) => {
                    self.state.log(
                        "warn",
                        format!("账号 {account_id} 下载器 {dl_id} 列表获取失败，跳过本轮扫描(避免容量误判): {e}"),
                    );
                    return Ok(0);
                }
            };
            let idx = self
                .state
                .dl_cache
                .update_tracker_index(account_id, dl_id, &list, tracker_hosts)
                .await;
            let mut views = if let Some(dc) = dl_cfg {
                assemble::assemble(
                    &list,
                    &acct.kind,
                    &Self::assemble_params(&acct, dc, &st, idx.same_site.clone()),
                    site.as_ref(),
                )
            } else {
                vec![]
            };
            // 用站点缓存补全 seeders/leechers/official（权威值），让被动以旧换新的魔力价值算准——
            // 与 reclaim_account/monitor_account 口径一致，避免 victim 用"半残"数据被误判低价值而误删
            // （尤其官方种：站点 team 判定比种名后缀准）。无缓存的种子保留 assemble 的兜底值。
            for m in &mut views {
                if !m.torrent_id.is_empty() {
                    if let Some(si) = self
                        .state
                        .dl_cache
                        .get_site(account_id, &m.torrent_id)
                        .await
                    {
                        m.seeders = si.seeders;
                        m.leechers = si.leechers;
                        m.official = si.official;
                        if si.created_at > 0 {
                            m.age_secs = (crate::util::now_secs() - si.created_at).max(0);
                        }
                    }
                }
            }
            nonmanaged_seeds += assemble::nonmanaged_same_site(&list, &idx.same_site).0;
            // 付费种保护累加(仅本站 autopt 托管种)：付费=有 dlrate 档且非免费。
            for t in &list {
                if !idx.same_site.contains(&t.hash) || !t.tags.iter().any(|x| x == tags::ROOT) {
                    continue;
                }
                let is_paid = tags::parse_dlrate(&t.tags)
                    .map(|d| !tags::dlrate_is_free(d))
                    .unwrap_or(false);
                if is_paid && t.progress < 1.0 {
                    managed_paid_remaining =
                        managed_paid_remaining.saturating_add(t.remaining_bytes());
                }
                let throttled = t.tags.iter().any(|x| x == tags::THROTTLED);
                if autopt_core::paid_protection::is_paused_paid(is_paid, throttled, t.progress) {
                    has_paused_paid = true;
                }
            }
            dl_active.push(list.iter().filter(|t| is_actively_downloading(t)).count());
            dl_committed.push(
                list.iter()
                    .filter(|t| is_actively_downloading(t) && has_download_source(t))
                    .map(|t| t.remaining_bytes())
                    .sum(),
            );
            dl_unsourced.push(
                list.iter()
                    .filter(|t| is_actively_downloading(t) && !has_download_source(t))
                    .map(|t| t.remaining_bytes())
                    .sum(),
            );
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
        // 各下载器近 1h 实测聚合**下行** EMA（B/s）——门控用它对名义限速做「需求感知封顶」，
        // 使真实吞吐远低于配置限速的盒（网络受限的 NAS）不再被高估容量而猛加下不完的种。
        // 取展示 EMA 的最长档（dashboard_speed_windows_secs 末档，默认 3600s）。缓存冷=None。
        let mut dl_dl_ema1h: Vec<Option<f64>> = Vec::with_capacity(dl_clients.len());
        // 各下载器上行「连续饱和起点」（0=未饱和/缓存冷）——「长期饱和只换不进」判定用。
        let mut dl_sat_since: Vec<i64> = Vec::with_capacity(dl_clients.len());
        // 浮动自适应用：账号内「已设限速」下载器的平滑上行 EMA 之和 / 限速之和（容量加权利用率）。
        let mut sum_up_ema = 0f64;
        let mut sum_up_limit = 0u64;
        for (dl_id, client) in &dl_clients {
            if let Some(c) = self.state.dl_cache.get(account_id, dl_id).await {
                // 用平滑 EMA 判饱和；限速/下行用缓存的 speed。
                dl_up_sat.push(c.speed.up_limit.map(|_| c.upload_saturated(sat_frac)));
                if let Some(lim) = c.speed.up_limit {
                    sum_up_ema += c.up_ema;
                    sum_up_limit += lim;
                }
                dl_dl_ema1h.push(c.dl_ema_disp.last().copied());
                dl_sat_since.push(c.saturated_since);
                dl_speed.push(Some(c.speed));
            } else {
                let s = client.speed_info().await.ok().flatten();
                dl_up_sat.push(
                    s.as_ref()
                        .and_then(|s| s.up_limit.map(|_| s.upload_saturated(sat_frac))),
                );
                if let Some(si) = &s {
                    if let Some(lim) = si.up_limit {
                        sum_up_ema += si.up_speed as f64; // 缓存冷时用瞬时上行兜底
                        sum_up_limit += lim;
                    }
                }
                dl_dl_ema1h.push(None); // 缓存冷：无 1h EMA → 门控回退名义速率
                dl_sat_since.push(0);
                dl_speed.push(s);
            }
        }
        // 上传链路是否已饱和：所有「已设上传限速」的下载器都达阈值（默认 90%，平滑 EMA）。
        // 仅用于挡「刷上行」候选（极高价值破例）；刷魔力候选不受影响。
        let upload_saturated = {
            let known: Vec<bool> = dl_up_sat.iter().flatten().copied().collect();
            !known.is_empty() && known.iter().all(|&s| s)
        };
        // 上传链路**长期**饱和（所有已设限速盒连续饱和 ≥24h）：边际上行≈0——新种只是把顶格的
        // 上行从旧种嘴里转移到新种嘴里，还要付出下载/磁盘/换血 churn 成本 → 连「极高价值破例」也取消，
        // 进入**只换不进**（现有热种衰减、EMA 跌破阈值后此门自动重开）。
        const SATURATED_LONG_SECS: i64 = 24 * 3600;
        let upload_saturated_long = upload_saturated && {
            let now = crate::util::now_secs();
            let known: Vec<(bool, i64)> = dl_up_sat
                .iter()
                .zip(dl_sat_since.iter())
                .filter_map(|(s, since)| s.map(|s| (s, *since)))
                .collect();
            !known.is_empty()
                && known
                    .iter()
                    .all(|(s, since)| *s && *since > 0 && now - *since >= SATURATED_LONG_SECS)
        };
        if upload_saturated {
            self.state.log(
                "info",
                format!(
                    "账号 {} 上传链路已饱和（≥{}% 限速，平滑值）：刷上行候选将被挡{}",
                    acct.id,
                    cfg.global.refresh.clamped().upload_saturation_pct,
                    if upload_saturated_long {
                        "；已连续饱和 ≥24h，极高价值破例一并取消（只换不进）"
                    } else {
                        "（极高价值破例）"
                    }
                ),
            );
        }

        // —— 「吞吐饥饿」告警（边沿触发）——某下载器有大量**有源**在途 backlog、近 1h 平滑均速(EMA)
        // 既低于名义限速 1/10 又低于绝对地板(5MiB/s) → 才算「下不动」。三重判据修掉两类历史误报：
        // ①无源种(0 做种者)的 remaining 不再被当"需求"（那是死种检测的事，属正常现象）；
        // ②名义限速远超盒子真实能力时不再结构性必报（绝对地板）。
        // 归因不再无证据地指控 max_connec（代码从未读过该值，历史文案属拍脑袋——已被用户实测证伪）。
        // 每小时至多告警一次；判据全取实时/持久值，重启安全。
        for (di, (dl_id, _)) in dl_clients.iter().enumerate() {
            let Some(Some(si)) = dl_speed.get(di) else {
                continue;
            };
            let Some(nominal) = si.dl_limit.filter(|&l| l > 0) else {
                continue;
            };
            let ema1h = dl_dl_ema1h.get(di).copied().flatten();
            let committed = dl_committed.get(di).copied().unwrap_or(0);
            if !autopt_core::bandwidth::is_throughput_starved(nominal, ema1h, committed) {
                continue;
            }
            let key = format!("{}:{}", acct.id, dl_id);
            let now = crate::util::now_secs();
            let should_warn = {
                let mut warned = self.state.stuck_warn_at.write().await;
                let last = warned.get(&key).copied().unwrap_or(0);
                if now - last >= 3600 {
                    warned.insert(key, now);
                    true
                } else {
                    false
                }
            };
            if should_warn {
                let measured = ema1h.unwrap_or(0.0).max(0.0);
                let unsourced = dl_unsourced.get(di).copied().unwrap_or(0);
                let unsourced_note = if unsourced > 0 {
                    format!(
                        "；另有无源在途 {:.1}GiB（0 做种者，不计入需求，死种检测将处理）",
                        unsourced as f64 / 1_073_741_824.0
                    )
                } else {
                    String::new()
                };
                let msg = format!(
                    "下载器 {dl_id} 下载吞吐持续偏低：近 1h 平滑均速 {:.0}KiB/s（配置限速 {:.0}MiB/s），\
                     有源在途 {:.1}GiB{unsourced_note}。autopt 已按实测吞吐自动收紧其在途预算。\
                     常见原因按概率：①在途种子的集群供给有限（做种者少/大家都在抢，PT 常态，无需处理）；\
                     ②带宽被该盒上非托管任务占用；③网络/端口转发异常。仅当「做种者充足的种子」也长期跑不动时才需排查②③。",
                    measured / 1024.0, nominal as f64 / (1024.0 * 1024.0),
                    committed as f64 / 1_073_741_824.0);
                self.state.log("warn", format!("账号 {} {msg}", acct.id));
                // warning 事件模板为 "[{scope}] {message}"，须填 scope/message（否则推送显示原始占位符）。
                self.state.notify(
                    Notification::new(NotifKind::Warning, now)
                        .var("scope", format!("{}·{dl_id}", acct.id))
                        .var("message", msg),
                );
            }
        }

        // 账号同站做种总数（托管 + 非托管）；≥50 则基础做种魔力饱和（m-team 50 上限）。
        let managed_seeds: usize = dl_views.iter().map(|v| v.len()).sum();
        let total_seeds = managed_seeds + nonmanaged_seeds;
        let base_saturated = total_seeds >= 50;
        // 普通(非官方)在管 + 非托管数：官方有条件保护的硬条件(普通槽 <50)用。
        // 非托管(用户自有)按普通计(保守占普通槽);官方种不占此槽。
        let regular_count =
            dl_views.iter().flatten().filter(|v| !v.official).count() + nonmanaged_seeds;
        if nonmanaged_seeds > 0 {
            self.state.log(
                "info",
                format!(
                    "账号 {} 同站做种 {}（托管 {} + 非托管 {}）{}",
                    acct.id,
                    total_seeds,
                    managed_seeds,
                    nonmanaged_seeds,
                    if base_saturated {
                        "；已达 50 做种上限，优先官方/高上传种子"
                    } else {
                        ""
                    },
                ),
            );
        }

        // —— 养号偏好「浮动自适应」：随上行利用率/做种成熟度连续调 权重·严格度·配额 ——
        // κ≈0（新下载器/上行没跑满）→ 放宽收种+优先上传速度；κ≈1（上行稳定/养久）→ 收紧+偏好魔力。
        let oldest_seed_secs = dl_views
            .iter()
            .flatten()
            .map(|v| v.seeding_secs)
            .max()
            .unwrap_or(0);
        let up_util = if sum_up_limit > 0 {
            Some((sum_up_ema / sum_up_limit as f64) / sat_frac.max(1e-6))
        } else {
            None
        };
        // 自动调节为**账号级**开关（像自动换挡，可见档位回显到滑条）；全局 adaptive 提供算法常量与总开关。
        let adaptive = cfg.global.adaptive.clamped();
        let use_adaptive = adaptive.enabled && acct.auto_tune;
        let (mut eff_weights, mut eff_strictness, mut eff_share) = if use_adaptive {
            let prev_kappa = self
                .state
                .adaptive_state
                .read()
                .await
                .get(account_id)
                .map(|s| s.kappa);
            let sig = autopt_core::adaptive::MaturitySignals {
                up_util,
                oldest_seed_secs,
                total_seeds,
                seed_cap: 50,
            };
            let eff = autopt_core::adaptive::effective(
                &sig,
                prev_kappa,
                acct.recommend_strictness,
                acct.upload_share(),
                &adaptive,
            );
            // 存快照供 WebUI 把当前档位实时回显到两个滑条（自动换挡可见）。
            self.state.adaptive_state.write().await.insert(
                account_id.to_string(),
                crate::state::AdaptiveSnapshot {
                    kappa: eff.kappa,
                    upload_share: eff.upload_share,
                    strictness: eff.strictness,
                    up_util,
                },
            );
            self.state.log(
                "info",
                format!(
                    "账号 {} 自适应 κ={:.2}（上行利用率 {} · 做种 {}/50 · 最久做种 {}d）→ 权重 w_up={:.2}/w_bonus={:.2}、严格度 {}、上行配额 {}%",
                    acct.id, eff.kappa,
                    up_util.map(|u| format!("{:.0}%", u * 100.0)).unwrap_or_else(|| "—".into()),
                    total_seeds, oldest_seed_secs / 86400,
                    eff.weights.w_up, eff.weights.w_bonus, eff.strictness, eff.upload_share,
                ),
            );
            (eff.weights, eff.strictness, eff.upload_share)
        } else {
            // 关闭自动调节：清掉快照（WebUI 据此恢复手动可拖），退回静态（均衡权重 + 用户原严格度/配额）。
            self.state.adaptive_state.write().await.remove(account_id);
            (
                scoring::Objective::Balanced.weights(),
                acct.recommend_strictness,
                acct.upload_share(),
            )
        };

        // 全站 free 是否生效：由**用户设定的时间窗**决定（零误判、零额外 API）。窗口内用更激进的搜索发现。
        // 限免按**站点类型**独立（限免是单个站点的事件，多站点各有各的窗口，不能共用）：取本账号所属站点类型的窗口。
        let fw_consts = st.free_window.clamped();
        let fw_active = fw_consts.active_at(crate::util::now_secs());

        // 搜索发现：不止「最新 100」——始终再按**体积降序**挖大体积高魔力种（非新的大/官方种仅搜最新会漏）；
        // free 窗口再多翻几页大种 + 一页最冷门(seeders 升序)挖稀缺高 rarity 种。多 pass 结果按 tid 去重。
        // 默认综合区(normal)；账号开启成人区则额外拉取 adult 区。
        let mut modes: Vec<&str> = vec!["normal"];
        if acct.include_adult {
            modes.push("adult");
        }
        // 扫描拆分：deep_scan_cron 有效即拆分开——scan_cron 轮退化为浅扫（追新 2 pass）；
        // 关闭拆分（空串/非法 cron）时浅扫轮回退历史全量 3 pass，行为与拆分前逐字节一致。
        use autopt_core::free_window::ScanDepth;
        let deep_split_on = crate::cronutil::next_after(acct.deep_scan_cron(&st), 0).is_some();
        // 限免窗口内浅扫轮已跑激进全集，深挖轮直接跳过（跑了只会双倍烧站点限频预算）。
        if depth == ScanDepth::Deep && fw_active {
            self.state.log(
                "info",
                format!(
                    "账号 {} 深挖扫描跳过：限免窗口内浅扫已覆盖全部发现 pass",
                    acct.id
                ),
            );
            return Ok(0);
        }
        let eff_depth = if depth == ScanDepth::Shallow && !deep_split_on {
            ScanDepth::Full
        } else {
            depth
        };

        // —— 非免费(付费)下载门控（安全：任何增加下载量的行为都需用户显式开启 + 分享率保护）——
        // 在**搜索之前**求 paid_ok：深挖轮只有付费门全过才追加「不限折扣·最大」pass（否则纯浪费限频）。
        // 取账号 profile（含累计上传/下载/分享率）；整份存入缓存供 monitor 读（规则2 用 U/D）。
        // 付费加种门控 = 总闸 allow_paid_download && 无被暂停付费种(规则3) && 当前分享率≥下限
        //   && 规则1 投影门(加已在管未下完付费种后，U/(D+2×预期) 仍≥min_ratio)
        //   && 规则1.5 上传冗余门(U-D > paid_min_surplus_gb，绝对量安全垫)。profile 失败→保守禁付费。
        let profile = site.profile().await.ok().flatten();
        let ratio = profile.as_ref().map(|p| p.ratio);
        if let Some(p) = &profile {
            self.state
                .account_ratio
                .write()
                .await
                .insert(account_id.to_string(), p.ratio);
            self.state
                .account_profile
                .write()
                .await
                .insert(account_id.to_string(), p.clone());
        }
        let (acct_up, acct_dl) = profile
            .as_ref()
            .map(|p| (p.uploaded, p.downloaded))
            .unwrap_or((0, 0));
        // 生效下限=软件地板 2.0 与配置取高（用户不能设更低）；地板恒 >0，旧「0=不设下限」语义废除。
        let paid_min_ratio = acct.paid_min_ratio_eff();
        let ratio_ok = ratio.map(|r| r >= paid_min_ratio).unwrap_or(false);
        let proj_ok = autopt_core::paid_protection::paid_add_allowed(
            acct_up,
            acct_dl,
            0,
            managed_paid_remaining,
            paid_min_ratio,
        );
        let surplus_bytes = (acct.paid_min_surplus_gb.max(0.0) * 1_073_741_824.0) as u64;
        let surplus_ok =
            autopt_core::paid_protection::paid_surplus_ok(acct_up, acct_dl, surplus_bytes);
        let paid_ok = acct.allow_paid_download
            && profile.is_some()
            && !has_paused_paid
            && ratio_ok
            && surplus_ok
            && proj_ok;
        if acct.allow_paid_download && !paid_ok {
            let reason = if profile.is_none() {
                "账号资料获取失败".to_string()
            } else if has_paused_paid {
                "存在被暂停的付费种（规则3：先清理再加）".to_string()
            } else if !ratio_ok {
                format!(
                    "当前分享率 {} < 生效下限 {:.2}（软件地板 2.0）",
                    ratio
                        .map(|r| format!("{r:.2}"))
                        .unwrap_or_else(|| "未知".into()),
                    paid_min_ratio
                )
            } else if !surplus_ok {
                format!(
                    "上传冗余 {:.1}GiB ≤ 下限 {:.0}GiB（规则1.5：冗余不足不开付费）",
                    acct_up.saturating_sub(acct_dl) as f64 / 1_073_741_824.0,
                    acct.paid_min_surplus_gb
                )
            } else {
                format!(
                    "投影分享率 U/(D+2×已在管付费剩余) < 生效下限 {:.2}",
                    paid_min_ratio
                )
            };
            self.state.log(
                "warn",
                format!("账号 {} 本轮禁止添加付费种：{reason}", acct.id),
            );
        }

        let plans = autopt_core::free_window::search_plans_for(
            eff_depth,
            fw_active,
            fw_consts.discover_pages,
            st.deep_scan_pages,
            paid_ok,
        );
        let depth_label = match eff_depth {
            _ if fw_active => "限免激进",
            ScanDepth::Shallow => "浅扫",
            ScanDepth::Deep => "深挖",
            ScanDepth::Full => "全量",
        };
        let mut candidates: Vec<TorrentView> = Vec::new();
        let mut seen_tid: HashSet<String> = HashSet::new();
        // **交错各区按 pass 轮发**（plan 外层、mode 内层）：站点限频是滚动配额，若一区跑完所有 pass 再跑
        // 下一区，排在后面的区（尤其成人区永远第二）会被前一区耗尽配额而全数限频→零候选。交错后每区的
        // base pass 最先发出，即便后续 pass 撞限频，各区也都已拿到最重要的候选。
        let mut mode_added: Vec<usize> = vec![0; modes.len()];
        for plan in &plans {
            for (mi, mode) in modes.iter().enumerate() {
                let q = SearchQuery {
                    mode: Some(mode.to_string()),
                    page: plan.page,
                    page_size: 100,
                    sort_field: plan.sort_field.map(|s| s.to_string()),
                    sort_dir: plan.sort_dir.map(|s| s.to_string()),
                    discount: plan.discount.map(|d| d.to_string()),
                    official_only: plan.official_only,
                    ..Default::default()
                };
                match site.search(&q).await {
                    Ok(c) => {
                        for t in c {
                            if seen_tid.insert(t.torrent_id.clone()) {
                                candidates.push(t);
                                mode_added[mi] += 1;
                            }
                        }
                    }
                    Err(e) => {
                        if plan.base {
                            self.state.log(
                                "error",
                                format!("账号 {} {} 区搜索失败: {}", acct.id, mode, e),
                            );
                            if *mode == "normal" {
                                return Ok(0); // 综合区基础搜索失败才中止；成人区/发现 pass 仅跳过
                            }
                        } else {
                            // 发现 pass best-effort：失败仅跳过（如站点不支持该排序字段）→ 降级到「仅最新」。
                            self.state.log(
                                "warn",
                                format!(
                                    "账号 {} {} 区发现搜索[{} {}]p{} 跳过: {}",
                                    acct.id,
                                    mode,
                                    plan.sort_field.unwrap_or("DEFAULT"),
                                    plan.sort_dir.unwrap_or("-"),
                                    plan.page,
                                    e
                                ),
                            );
                        }
                    }
                }
            }
        }
        for (mi, mode) in modes.iter().enumerate() {
            self.state.log(
                "info",
                format!(
                    "账号 {} {} 区[{}]搜索发现 {} 个去重候选（{} 个 pass{}）",
                    acct.id,
                    mode,
                    depth_label,
                    mode_added[mi],
                    plans.len(),
                    if fw_active {
                        "，free 窗口激进发现"
                    } else {
                        ""
                    }
                ),
            );
        }

        // 顺带把搜索结果的站点数据(seeders/official/当前折扣档)写入内存缓存，供回收算魔力 + 监控核验改档（零额外请求）。
        let cache_now = crate::util::now_secs();
        for c in &candidates {
            // 免费到期时刻对齐 300s 栅格，避免搜索→缓存/加种三处 now 抖动导致每轮换档 churn。
            let dl_end = if c.is_free && c.free_remaining_secs > 0 {
                ((cache_now + c.free_remaining_secs) / 300) * 300
            } else {
                0
            };
            self.state
                .dl_cache
                .put_site(
                    account_id,
                    &c.torrent_id,
                    crate::cache::SiteInfo {
                        seeders: c.seeders,
                        leechers: c.leechers,
                        official: c.official,
                        created_at: c.created_at,
                        dlrate: tags::dlrate(&c.discount, dl_end),
                        seen_at: cache_now,
                    },
                )
                .await;
        }

        // —— 全站 free 窗口（用户设定时间）：在自适应 κ 产出之上叠加激进抢种覆盖（偏魔力·放宽·加额·收尾期限）——
        let mut fw_max_add: Option<usize> = None;
        // 限免窗口内的「下完期限」（距窗口结束秒数），由限免自动调整逻辑 apply_override 给出；None=不在窗口内。
        let mut fw_deadline: Option<i64> = None;
        if fw_active {
            // 距窗口结束剩余秒数喂给限免自动调整（其内含「临近结束 taper 加种放大 + 设下完期限」的收尾逻辑）。
            let remaining = fw_consts.remaining_at(crate::util::now_secs()).unwrap_or(0);
            let o = autopt_core::free_window::apply_override(
                &eff_weights,
                eff_strictness,
                eff_share,
                acct.max_add_per_cycle,
                &fw_consts,
                remaining,
            );
            eff_weights = o.weights;
            eff_strictness = o.strictness;
            eff_share = o.upload_share;
            fw_max_add = Some(o.max_add as usize);
            fw_deadline = Some(o.deadline_secs);
            self.state.log(
                "info",
                format!("账号 {} 处于全站 free 窗口：偏魔力·严格度→{}·上行配额→{}%·每轮抓取→{}·放宽下载门控",
                    acct.id, eff_strictness, eff_share, o.max_add),
            );
        }

        // 配额：把**本轮有效** max_add（限免时为放大后的 fw_max_add，否则基准）拆成 上行/魔力 两类。某档为 0 即禁用该类。
        let eff_max_add = fw_max_add.unwrap_or(acct.max_add_per_cycle as usize) as u32;
        let (mut up_quota, mut bn_quota) = acct.quota_split_total(eff_max_add, eff_share);
        // 下载器种子偏好：若没有任何启用的下载器接受某一类型，则该类型配额清零、并入另一类型
        // （否则配额会浪费在注定无处安放的候选上——「仅上行/仅魔力」下载器即据此整体生效）。
        let any_up_dl = acct
            .downloaders
            .iter()
            .any(|d| d.enabled && d.accepts.allows_upload());
        let any_bn_dl = acct
            .downloaders
            .iter()
            .any(|d| d.enabled && d.accepts.allows_bonus());
        let quota_total = up_quota + bn_quota;
        if !any_up_dl {
            up_quota = 0;
            bn_quota = quota_total;
        } else if !any_bn_dl {
            bn_quota = 0;
            up_quota = quota_total;
        }
        // 组合反馈式动态准入：候选须**相对当前持仓**够好（魔力能挤进前 50 / 上行超持仓分位），
        // 取代固定阈值。持仓从在管视图派生（含非托管做种数占 50 槽），按严格度调名次/分位/裕度。
        let managed_flat: Vec<ManagedView> = dl_views.iter().flatten().cloned().collect();
        let portfolio =
            relative_admission::Portfolio::from_views(&managed_flat, nonmanaged_seeds, &magic);
        // 账号级「非官方 50 魔力槽」cutoff：被动以旧换新的 victim 价值据此槽感知(槽外僵尸魔力归零→更易换出)。
        let bonus_cutoff = scoring::regular_slot_cutoff(
            &managed_flat,
            magic.regular_slot_cap,
            nonmanaged_seeds,
            &magic,
        );
        let tuning = cfg.global.tuning.clamped();
        let rel_params = relative_admission::RelParams::derive(eff_strictness, &tuning);

        // 分类：仅匹配上行→上行；仅匹配魔力→魔力；同时匹配→魔力；都不匹配→不准入。
        // 各类用各自权重评分。（分类仅用于添加阶段，不持久化。）
        let mut rel_rejected = 0usize;
        // 选种预筛:集群无完整源(seeders==0)的种永远下不完 → 不加(死种预筛)。仅对能提供可信 seeders 的站点(m-team)
        // 启用;新种给 announce 宽限。绝不用低-非零 seeders 判死(那是优质上传种形态)。
        let dead_cfg = autopt_core::deadseed::DeadParams::default();
        let seeders_reliable = acct.kind == "mteam";
        let mut dead_skipped = 0usize;
        // 「最近加过/删过」台账：①冷却——刚被回收/死种/止损删掉的种 N 小时内不重新准入（打断
        // 「删了下轮又加回」死循环）；②已加台账——tid 解析不出的在库种（空 comment）不在 existing 里，
        // 靠台账挡重复加种（曾单种 72h 重复加 212 次、每次白耗一次站点下载令牌）。
        let recent_blocked = self.state.recent_blocked_tids(account_id).await;
        let mut cooldown_skipped = 0usize;
        let mut admitted: Vec<(TorrentView, f64, CandKind)> = candidates
            .into_iter()
            .filter(|c| !existing.contains(&c.torrent_id))
            .filter(|c| {
                if recent_blocked.contains(&c.torrent_id) {
                    cooldown_skipped += 1;
                    return false;
                }
                true
            })
            .filter(|c| {
                if seeders_reliable
                    && autopt_core::deadseed::undownloadable_on_search(
                        c.seeders,
                        c.age_secs,
                        c.size_bytes,
                        &dead_cfg,
                    )
                {
                    dead_skipped += 1;
                    return false;
                }
                true
            })
            .filter_map(|c| {
                // 非免费种：仅在允许付费下载且分享率达标时才考虑（默认全部挡掉，保护下载量/分享率）。
                if !c.is_free && !paid_ok {
                    return None;
                }
                let v = serde_json::to_value(&c).unwrap_or_default();
                let bn = bn_quota > 0 && acct.bonus_rules.evaluate(&v).matched;
                let up = up_quota > 0 && acct.upload_rules.evaluate(&v).matched;
                if !bn && !up {
                    return None;
                }
                let cv = candidate_view(&c);
                // 相对持仓的反馈式准入（冷启动持仓不足时自动旁路）。
                // **上行优先**：只要候选作为「刷上行」种能准入，就按上行收——下载绝不被「魔力 50 槽」
                // 准入规则卡住（用户策略：种子按上传价值轮替，跑不出速度的被换掉）。仅当它不匹配上行
                // 规则、或上行也不准入时，才退回看魔力准入。任一准入即收；都不过才挡。
                let up_ok = up
                    && relative_admission::admit(&cv, false, &portfolio, &rel_params, &magic)
                        .admitted();
                let bn_ok = bn
                    && relative_admission::admit(&cv, true, &portfolio, &rel_params, &magic)
                        .admitted();
                let kind = match classify_kind(fw_active, c.official, up_ok, bn_ok) {
                    Some(k) => k,
                    None => {
                        rel_rejected += 1;
                        return None;
                    }
                };
                // 评分用「浮动自适应」有效权重（κ 在上行↔魔力间漂移）；kind 仍用于配额/规则路由。
                let score = scoring::candidate_score(&cv, &eff_weights, &magic);
                Some((c, score, kind))
            })
            .collect();
        admitted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let hit = admitted.len();
        if rel_rejected > 0 {
            self.state.log(
                "info",
                format!(
                    "账号 {} 组合反馈准入：{} 个候选因不及当前持仓被挡",
                    acct.id, rel_rejected
                ),
            );
        }
        if dead_skipped > 0 {
            self.state.log(
                "info",
                format!(
                    "账号 {} 死种预筛：{} 个候选因集群无完整源(seeders=0)被跳过不加",
                    acct.id, dead_skipped
                ),
            );
        }
        if cooldown_skipped > 0 {
            self.state.log(
                "info",
                format!(
                    "账号 {} 删除冷却/已加台账：{} 个候选被跳过（近期删过或已在库）",
                    acct.id, cooldown_skipped
                ),
            );
        }

        let max_add = fw_max_add.unwrap_or(acct.max_add_per_cycle as usize);
        // 尝试名单冗余 1.5×（给空间/失败留余地）。
        let try_n = ((max_add as f64 * 1.5).ceil() as usize).max(max_add);
        if hit > 0 {
            self.state.log(
                "info",
                format!(
                    "账号 {} 命中 {} 个（配额 上行 {} / 魔力 {}），按优秀度取前 {} 个尝试",
                    acct.id,
                    hit,
                    up_quota,
                    bn_quota,
                    try_n.min(hit)
                ),
            );
        }

        let mut added = 0usize;
        let mut added_up = 0u32;
        let mut added_bn = 0u32;
        // 突发预留每轮只给最优的那一个高价值新种（候选已按评分降序，故首个用到突发的即最优）。
        let mut burst_used = false;
        // 滚动替换安全闸：每轮被动回收(真删)总数封顶，避免一次性大批删种（每 5 分钟一轮，逐轮收敛）。
        let evict_cap = (max_add * 2).max(6);
        let mut evicted_total = 0usize;
        // 本轮已加到各下载器的新种数（都在下载，计入 free 窗口下载竞争）。
        let mut added_to: Vec<usize> = vec![0; dl_clients.len()];
        // 本轮已加到各下载器的新种**字节总和**（计入全局字节预算的已承诺量）。
        let mut added_bytes: Vec<u64> = vec![0; dl_clients.len()];
        // 规则1 逐候选投影预算：每加一个付费种，其 size 计入「预期下载量」，收紧下一个付费种的门槛。
        let mut running_paid_remaining = managed_paid_remaining;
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
            // 规则1 逐候选投影门控：付费候选加入后，投影分享率 U/(D+2×(本种+已在管未下完付费剩余)) 须仍 ≥ min_ratio。
            if !c.is_free
                && !autopt_core::paid_protection::paid_add_allowed(
                    acct_up,
                    acct_dl,
                    c.size_bytes,
                    running_paid_remaining,
                    acct.paid_min_ratio_eff(),
                )
            {
                self.state.log(
                    "info",
                    format!(
                        "账号 {} 跳过付费种 {}（{:.1}GiB）：加入后投影分享率将低于生效下限 {:.2}",
                        acct.id,
                        c.name,
                        c.size_gb,
                        acct.paid_min_ratio_eff()
                    ),
                );
                continue;
            }
            // 刷上行类受上行饱和约束；极高价值种破例（见下）。刷魔力类不受上行饱和。
            // 注：不再因「50 做种位已满」硬挡魔力候选——50 槽只折扣其评分（SATURATED_BASE_FACTOR），
            // 是否收下交给容量 / 滚动替换裁决（用户策略：种子按上传价值轮替，跑不出速度的被换掉）。
            // 上行饱和门控：刷上行候选避开「上行已饱和」的下载器（按权重级联到未饱和者）；
            // 极高价值种破例（无视饱和）——但**长期饱和（≥24h）时破例取消**：边际上行≈0，只换不进。
            let extreme = !upload_saturated_long
                && scoring::upload_potential(&candidate_view(&c)) >= scoring::HIGH_UPLOAD_POTENTIAL;
            let gate_upload = matches!(kind, CandKind::Upload) && !extreme;
            self.state.log(
                "info",
                format!(
                    "账号 {} 候选: [{}] {} ({:.2}GiB, 评分 {:.2})",
                    acct.id, c.torrent_id, c.name, c.size_gb, score
                ),
            );
            // 加权选下载器：启用 +「种子偏好」接受本类 +（刷上行且非极高价值时）排除上行已饱和的下载器。
            // 偏好软加权：偏好本类的下载器权重×2、允许但非偏好×0.5，多下载器时把候选路由到对口机器。
            let is_up = matches!(kind, CandKind::Upload);
            let mut pref_blocked = false; // 仅因「种子偏好」被全部排除（区分于上行饱和）
            let bindings: Vec<alloc::Binding> = acct
                .downloaders
                .iter()
                .enumerate()
                .filter(|(_, d)| d.enabled)
                // 仅纳入「运行态已连接」的下载器：配置启用但未连上的会让 idx_of 退回 0 号、错借他人账目。
                .filter(|(_, d)| dl_clients.iter().any(|(id, _)| id == &d.id))
                .filter(|(_, d)| {
                    // 种子偏好硬过滤：仅上行下载器拒收魔力种、仅魔力下载器拒收上行种。
                    let ok = if is_up {
                        d.accepts.allows_upload()
                    } else {
                        d.accepts.allows_bonus()
                    };
                    if !ok {
                        pref_blocked = true;
                    }
                    ok
                })
                .filter(|(_, d)| {
                    if !gate_upload {
                        return true;
                    }
                    let di = idx_of(&dl_clients, &d.id);
                    !dl_up_sat.get(di).copied().flatten().unwrap_or(false)
                })
                .map(|(i, d)| alloc::Binding {
                    index: i,
                    weight: d.weight * d.preference.weight_bias(is_up),
                    used: dl_used
                        .get(idx_of(&dl_clients, &d.id))
                        .copied()
                        .unwrap_or(0),
                    capacity_cap: d.capacity_cap,
                })
                .collect();
            // 无可用下载器 → 放弃本候选：区分「种子偏好限制」与「上行饱和」两种原因。
            if bindings.is_empty() {
                let reason = if pref_blocked && !gate_upload {
                    "无接受该类型种子的下载器（种子偏好限制）"
                } else {
                    "所有下载器上行已饱和（极高价值种才破例）"
                };
                self.state.log(
                    "info",
                    format!("账号 {} 跳过 {}：{}", acct.id, c.name, reason),
                );
                continue;
            }

            // 先尝试不超额放下（used+size ≤ cap）；放不下再走被动回收（删更劣旧种以旧换新，
            // 仍以压回 cap 内为目标）；若旧种都未达 H&R 无法回收，则**仅对上传潜力非常高的**
            // 新种动用「额外缓存容量」先收下（之后回收继续清理至 cap 内）。普通种宁可不收，
            // 不浪费稀缺的突发空间。
            // 允许放置/回收的下载器集合 = 上面 bindings 的下标（刷上行已排除饱和者）。
            let allowed: HashSet<usize> = bindings.iter().map(|b| b.index).collect();
            let (pick, victims): (usize, Vec<ManagedView>) = match alloc::select(
                &bindings,
                c.size_bytes,
            ) {
                Some(i) => (i, vec![]),
                None => match try_passive_evict(
                    &c,
                    &acct,
                    &dl_clients,
                    &dl_used,
                    &dl_views,
                    &eff_weights,
                    &allowed,
                    regular_count,
                    bonus_cutoff,
                    &magic,
                ) {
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
                            if let Some(plan) = try_burst_evict(
                                &c,
                                &acct,
                                &dl_clients,
                                &dl_used,
                                &dl_views,
                                &eff_weights,
                                &allowed,
                                regular_count,
                                bonus_cutoff,
                                &magic,
                            ) {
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

            // —— 下载带宽门控：须有较大把握在「免费下完期限」内下完，否则跳过（避免下到一半免费结束、
            // 已下部分被计入下载量而浪费）。**期限取法**：
            //  · 全站限免窗口内 → 用 `fw_deadline`（=距窗口结束剩余时间，由**限免自动调整** apply_override 给出），
            //    且**不放宽**——「限免临近结束时只收下得完的种」的收尾控制已内建于限免自动调整逻辑；
            //  · 窗口外的个体 free 种 → 用个体 free 剩余（旧逻辑）。
            let deadline_secs: Option<i64> = if let Some(rem) = fw_deadline {
                Some(rem)
            } else if c.is_free && c.free_remaining_secs > 0 {
                Some(c.free_remaining_secs)
            } else {
                None
            };
            // —— 全局字节预算门控（消化能力锚定，**所有候选**都过，含无期限的付费/官方种）——
            // 约束：`已承诺剩余字节(在下·有源 + 本轮已加) + 本种 ≤ 有效速率 × min(下完期限, 消化视界) × 余量`。
            // 消化视界（inflight_horizon_hours，默认 4h）修掉两个历史病根：①免费期长/无限期免费时
            // 预算=速率×期限（可达数百 GiB~天文数字），在途积压 332GiB 即由此来；②无 deadline 候选
            // （官方付费种）原本完全没有字节门。自限流：承诺越多闸门自动越紧；下完释放承诺→下轮可再收。
            if let Some(Some(si)) = dl_speed.get(di) {
                // 有效速率：**需求感知封顶**——有 backlog 的盒按近 1h 实测下行封顶名义限速，
                // 空闲快盒仍用名义（committed 小=没活干、非没能力）；未设限速则用实测 EMA、冷则瞬时。
                let committed_backlog = dl_committed.get(di).copied().unwrap_or(0);
                let ema1h = dl_dl_ema1h.get(di).copied().flatten();
                let rate = match si.dl_limit.filter(|&l| l > 0) {
                    Some(lim) => {
                        autopt_core::bandwidth::effective_dl_rate(lim, ema1h, committed_backlog)
                    }
                    None => ema1h.map(|e| e.max(0.0) as u64).unwrap_or(si.dl_speed),
                };
                if rate > 0 {
                    let horizon = (tuning.inflight_horizon_hours * 3600.0) as i64;
                    let capacity =
                        autopt_core::bandwidth::byte_budget(rate, deadline_secs, horizon);
                    let committed = committed_backlog as u128 + added_bytes[di] as u128;
                    let available = capacity.saturating_sub(committed);
                    if c.size_bytes as u128 > available {
                        let why = if fw_deadline.is_some() {
                            "限免窗口"
                        } else if deadline_secs.is_some() {
                            "个体 free"
                        } else {
                            "消化视界"
                        };
                        self.state.log("info", format!(
                            "账号 {} 跳过 {}（{:.1}GiB）：{} 预算内已承诺下载量将超上限（可下约 {:.0}GiB、已承诺 {:.0}GiB），在途只囤消化得动的量",
                            acct.id, c.name, c.size_gb, why,
                            capacity as f64 / 1_073_741_824.0, committed as f64 / 1_073_741_824.0));
                        continue;
                    }
                }
            }
            if deadline_secs.is_some() {
                // 轻量 seeder 先验：大种（>20GiB）且做种人数极少（<5）→ 限期内下不快，跳过。
                // **不再豁免刚发布的新种**（旧豁免正是 0~1 源大种白下事故的放行通道）——
                // 大种等 1~2 轮扫描（15~30min）确认真实做种者再收，热种跑不掉、代价 <5%（实证）。
                const BIG_BYTES: u64 = 20 * 1024 * 1024 * 1024;
                if c.size_bytes > BIG_BYTES && c.seeders < 5 {
                    self.state.log(
                        "info",
                        format!(
                            "账号 {} 跳过 {}（{:.1}GiB）：做种人数仅 {}、大种限期内下不快{}",
                            acct.id,
                            c.name,
                            c.size_gb,
                            c.seeders,
                            if c.age_secs <= 1800 {
                                "（新发布，待下轮确认真实源后再收）"
                            } else {
                                "，优先挑高做种数能快下完的"
                            }
                        ),
                    );
                    continue;
                }
            }

            // 滚动替换安全闸：本轮被动回收(真删)若超上限，则不收该候选（留待下轮），避免一次性大批删种。
            if !victims.is_empty() && evicted_total + victims.len() > evict_cap {
                self.state.log(
                    "info",
                    format!(
                        "账号 {} 跳过 {}：本轮滚动替换已达上限 {} 个，留待下轮",
                        acct.id, c.name, evict_cap
                    ),
                );
                continue;
            }

            // —— 被动回收：先腾位（dry_run 仅预览、不发通知）——
            if !victims.is_empty() {
                evicted_total += victims.len();
                let freed: u64 = victims.iter().map(|v| v.size_bytes).sum();
                if dry_run {
                    self.state.log(
                        "info",
                        format!(
                            "[模拟] 账号 {} 被动回收：为换入 {} 将删 {} 个旧种（腾 {:.2}GiB）",
                            acct.id,
                            c.name,
                            victims.len(),
                            freed as f64 / 1_073_741_824.0
                        ),
                    );
                } else {
                    for v in &victims {
                        if let Err(e) = client.delete(&v.info_hash, true).await {
                            self.state
                                .log("error", format!("被动回收删除失败 {}: {e}", v.name));
                        } else {
                            self.state
                                .log("warn", format!("已被动回收(真删) {}", v.name));
                            self.state
                                .audit(
                                    "delete",
                                    format!("{}:{}:{}", acct.id, dl_cfg.id, v.torrent_id),
                                )
                                .await;
                            // 冷却：刚被判低价值换出的种 24h 内不重新准入（防「删了下轮又加回」振荡）。
                            self.state
                                .mark_recent(
                                    &acct.id,
                                    &v.torrent_id,
                                    crate::state::RecentKind::EvictDeleted,
                                )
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
                    format!(
                        "[模拟] 账号 {} 将加种 [{}] {} @ {}",
                        acct.id, c.torrent_id, c.name, dl_cfg.id
                    ),
                );
                added += 1;
                if matches!(kind, CandKind::Upload) {
                    added_up += 1;
                } else {
                    added_bn += 1;
                }
                added_to[di] += 1;
                added_bytes[di] += c.size_bytes;
                if !c.is_free {
                    running_paid_remaining = running_paid_remaining.saturating_add(c.size_bytes);
                }
                if let Some(u) = dl_used.get_mut(di) {
                    *u += c.size_bytes;
                }
            } else {
                // 有限期 free → 记下到期时刻（对齐 300s 栅格，与缓存口径一致，避免每轮换档 churn）；非 free / 永久 free 不记。
                let free_until = if c.is_free && c.free_remaining_secs > 0 {
                    Some(((crate::util::now_secs() + c.free_remaining_secs) / 300) * 300)
                } else {
                    None
                };
                match self
                    .download_one(
                        site.as_ref(),
                        &c.torrent_id,
                        &acct,
                        dl_cfg,
                        client.as_ref(),
                        free_until,
                        c.discount.clone(),
                        kind,
                    )
                    .await
                {
                    Ok(_) => {
                        // 已加台账：tid 解析不出的种（空 comment）不会进 existing，靠台账挡后续轮重复加种。
                        self.state
                            .mark_recent(&acct.id, &c.torrent_id, crate::state::RecentKind::Added)
                            .await;
                        added += 1;
                        if matches!(kind, CandKind::Upload) {
                            added_up += 1;
                        } else {
                            added_bn += 1;
                        }
                        added_to[di] += 1;
                        added_bytes[di] += c.size_bytes;
                        if !c.is_free {
                            running_paid_remaining =
                                running_paid_remaining.saturating_add(c.size_bytes);
                        }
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
                    Err(e) => {
                        let es = e.to_string();
                        if es.contains("Fails.") {
                            // qBit 明确拒绝（通常=种子已存在，tid 解析不出才没进 existing）：
                            // 记入已加台账，后续轮不再白耗站点下载令牌重复尝试。
                            self.state
                                .mark_recent(
                                    &acct.id,
                                    &c.torrent_id,
                                    crate::state::RecentKind::Added,
                                )
                                .await;
                            self.state.log("warn", format!(
                                "加种被拒 [{}]（qBit 返回 Fails.，通常=已存在）：记入台账，48h 内不再重试", c.torrent_id));
                        } else {
                            self.state
                                .log("error", format!("加种失败 [{}]: {e}", c.torrent_id));
                        }
                    }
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
        discount: autopt_core::model::Discount,
        kind: CandKind,
    ) -> anyhow::Result<()> {
        let src = match site.gen_download(torrent_id).await? {
            DownloadSource::Url(u) => Source::Url(u),
            DownloadSource::Bytes(b) => Source::Bytes(b),
        };
        // torrent_id 不再单独打 `tid:` 标签——由种子文件自带的 comment 派生（见 tags::resolve_tid）。
        // 也不再打来源标签（src:scan/adopt）——托管即一视同仁，ROOT 标签已标识 autopt 托管。
        let mut tag_list = vec![tags::ROOT.to_string(), tags::site(&acct.kind), acct.tag()];
        // 加种目的持久化(upload/bonus):monitor 据此仅对刷上行种做文件优化,魔力种绝不关文件。
        tag_list.push(match kind {
            CandKind::Upload => tags::UPLOAD.to_string(),
            CandKind::Bonus => tags::BONUS.to_string(),
        });
        // 折扣档标签（**每种必打**）：免费带到期时间(free_until)→ `dlrate_free_<ts>`；无到期/非免费按档。
        // 监控据此判断是否受分享率保护（免费永不限速）、free 到期后重新核验改 half/full。
        tag_list.push(tags::dlrate(&discount, free_until.unwrap_or(0)));
        let opts = AddOpts {
            save_path: dl.save_path.clone(),
            category: dl.category.clone(),
            tags: tag_list,
            paused: dl.paused_on_add,
        };
        client.add(src, &opts).await?;
        self.state.log(
            "info",
            format!("账号 {} 已加种 [{}] @ {}", acct.id, torrent_id, dl.id),
        );
        self.state
            .audit("add", format!("{}:{}:{}", acct.id, dl.id, torrent_id))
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
        // 清「槽外零魔力零上传僵尸」每轮每下载器封顶，逐 reclaim tick 收敛(避免站点数据抽风时一轮大删)。
        const PRUNE_CAP_PER_CYCLE: usize = 15;
        // 「冷种换热种」每轮每下载器封顶(比僵尸清理更保守：会删仍在魔力槽内的冷种，故小步逐轮)。
        const COLD_ROTATE_CAP_PER_CYCLE: usize = 5;
        // 「冷种换热种」触发的容量占用阈值：托管字节达 capacity_cap 的此比例才 swap（有空位时保广度、绝不删）。
        const COLD_ROTATE_FULLNESS_PCT: f64 = 0.85;
        // 「冷种换热种」种子数上限贴边 buffer：种子总数 + 此值 ≥ 下载器 active 上限 即视为接近装满（留 2 个身位换种）。
        const COLD_ROTATE_COUNT_BUFFER: usize = 2;

        let (site, dl_clients): (
            Arc<dyn autopt_site::SiteAdapter>,
            Vec<(String, Arc<dyn Downloader>)>,
        ) = {
            let accounts = self.state.accounts.read().await;
            let Some(rt) = accounts.iter().find(|a| a.id == account_id) else {
                return Ok(());
            };
            (
                rt.site.clone(),
                rt.downloaders
                    .iter()
                    .map(|d| (d.id.clone(), d.client.clone()))
                    .collect(),
            )
        };
        let tracker_hosts = site.tracker_hosts();
        let magic = site.magic_model();
        let now = crate::util::now_secs();

        // —— Pass 1：聚合**所有**下载器的在管视图(补全站点数据 + 保留规则) + 账号级非托管做种数 ——
        // 50 魔力槽是**账号级**(m-team 按账号计非官方前 50 计魔力),故槽 cutoff 必须用全账号在管 + 非托管
        // 一起排名,再据此在每个下载器上决定回收/清僵尸——否则各下载器各留 50 个、账号级仍超额。
        let mut nonmanaged_seeds = 0usize;
        let mut per_dl: Vec<(String, Arc<dyn Downloader>, Vec<ManagedView>)> = vec![];
        // 各下载器的**种子总数**(含非托管)——与 per_dl 同序索引，用于「种子数上限(qBit 队列上限)感知」的
        // 接近装满判定：autopt 按字节管理，但若下载器种子数逼近其 active 上限，也算需腾位（否则新种只排队不做种）。
        let mut dl_total_count: Vec<usize> = vec![];
        for (dl_id, client) in &dl_clients {
            let Some(dl) = acct.downloader(dl_id) else {
                continue;
            };
            let list = match client.list().await {
                Ok(l) => l,
                Err(e) => {
                    self.state.log("warn", format!("账号 {account_id} 下载器 {dl_id} 列表获取失败，跳过本轮回收(避免误判): {e}"));
                    continue;
                }
            };
            let idx = self
                .state
                .dl_cache
                .update_tracker_index(account_id, dl_id, &list, tracker_hosts)
                .await;
            let mut managed = assemble::assemble(
                &list,
                &acct.kind,
                &Self::assemble_params(&acct, dl, &st, idx.same_site.clone()),
                site.as_ref(),
            );
            // 用站点缓存补全 seeders/leechers/official/age（下载器不提供），让魔力/槽感知算准。
            for m in &mut managed {
                if !m.torrent_id.is_empty() {
                    if let Some(si) = self
                        .state
                        .dl_cache
                        .get_site(account_id, &m.torrent_id)
                        .await
                    {
                        m.seeders = si.seeders;
                        m.leechers = si.leechers;
                        m.official = si.official;
                        if si.created_at > 0 {
                            m.age_secs = (now - si.created_at).max(0);
                        }
                    }
                }
            }
            // 回收保留规则：命中者标记受保护、不被回收。
            apply_retention(&mut managed, &acct.retention_rules);
            nonmanaged_seeds += assemble::nonmanaged_same_site(&list, &idx.same_site).0;
            dl_total_count.push(list.len());
            per_dl.push((dl_id.clone(), client.clone(), managed));
        }

        // —— 跨下载器去重（根绝"同一种子挂两遍"）——
        // 同一账号下、同一种子（info_hash）被多个下载器各挂一份 = 纯浪费空间：魔力是**账号级**、每个种只算一次，
        // 多挂不增魔力、只多占一份磁盘。保留最优一份（受保护 > 累计上传多 > 做种久），删掉多余份。
        // 删任一多余份后账号仍在做该种，H&R 天然满足（另一份还在做种），安全。
        {
            let mut by_hash: std::collections::HashMap<String, Vec<(usize, usize)>> =
                std::collections::HashMap::new();
            for (di, (_, _, mvs)) in per_dl.iter().enumerate() {
                for (mi, m) in mvs.iter().enumerate() {
                    if !m.info_hash.is_empty() {
                        by_hash
                            .entry(m.info_hash.clone())
                            .or_default()
                            .push((di, mi));
                    }
                }
            }
            let mut redundant: Vec<(usize, usize)> = vec![];
            for copies in by_hash.values() {
                if copies.len() < 2 {
                    continue;
                }
                let keep = *copies
                    .iter()
                    .max_by(|a, b| {
                        let ma = &per_dl[a.0].2[a.1];
                        let mb = &per_dl[b.0].2[b.1];
                        (ma.protected, ma.uploaded_bytes, ma.seeding_secs).cmp(&(
                            mb.protected,
                            mb.uploaded_bytes,
                            mb.seeding_secs,
                        ))
                    })
                    .unwrap();
                for &c in copies {
                    if c != keep {
                        redundant.push(c);
                    }
                }
            }
            const DEDUP_CAP_PER_CYCLE: usize = 10;
            let mut deleted: HashSet<(usize, usize)> = HashSet::new();
            for &(di, mi) in redundant.iter().take(DEDUP_CAP_PER_CYCLE) {
                let (dl_id, client, mvs) = &per_dl[di];
                let m = &mvs[mi];
                if dry_run {
                    self.state.log("info", format!(
                        "账号 {account_id} [dry-run] 跨下载器去重：将删除多余副本 {} @ {}（{:.1}GiB，另有一份保留）",
                        m.name, dl_id, m.size_bytes as f64 / 1_073_741_824.0));
                    continue;
                }
                if client.delete(&m.info_hash, true).await.is_ok() {
                    deleted.insert((di, mi));
                    self.state.log("warn", format!(
                        "账号 {account_id} 跨下载器去重：删除多余副本 {} @ {}（{:.1}GiB，同种另一份保留，释放空间）",
                        m.name, dl_id, m.size_bytes as f64 / 1_073_741_824.0));
                    self.state
                        .audit(
                            "delete",
                            format!("{account_id}:{dl_id}:dup_across_downloaders:{}", m.name),
                        )
                        .await;
                }
            }
            // 从在管视图剔除已删副本，避免后续回收/cutoff 对已删项操作。
            if !deleted.is_empty() {
                for (di, (_, _, mvs)) in per_dl.iter_mut().enumerate() {
                    let mut keep_mi = 0usize;
                    mvs.retain(|_| {
                        let drop = deleted.contains(&(di, keep_mi));
                        keep_mi += 1;
                        !drop
                    });
                }
            }
        }

        // 账号级「非官方 50 魔力槽」cutoff：全账号非官方在管 + 非托管一起排名(与准入侧同源)。
        // 按 info_hash 去重（同种多挂只计一次，防重复计数抬高/压低槽门槛）。
        let all_managed: Vec<ManagedView> = {
            let mut seen: HashSet<String> = HashSet::new();
            per_dl
                .iter()
                .flat_map(|(_, _, m)| m.iter().cloned())
                .filter(|m| m.info_hash.is_empty() || seen.insert(m.info_hash.clone()))
                .collect()
        };
        let bonus_cutoff = scoring::regular_slot_cutoff(
            &all_managed,
            magic.regular_slot_cap,
            nonmanaged_seeds,
            &magic,
        );

        // —— Pass 2：逐下载器删除集 = 空间压力(仅 active) ∪ 槽外零魔力零上传僵尸清理(含 passive,封顶) ——
        let mut preview: Vec<ReclaimItem> = vec![];
        for (di, (dl_id, client, managed)) in per_dl.iter().enumerate() {
            let Some(dl) = acct.downloader(dl_id) else {
                continue;
            };
            let is_upload_box = dl.preference == crate::config::DownloaderPreference::PreferUpload;
            // ① 空间压力：仅 active 下载器，压回 cap 内(槽感知双排行,槽外僵尸魔力归零→更先删)。
            let space_del: Vec<usize> = if dl.does_active_reclaim() {
                let managed_used: u64 = managed.iter().map(|m| m.size_bytes).sum();
                let need = compute_need_bytes(dl, managed_used);
                scoring::select_reclaim(
                    managed,
                    need,
                    acct.allow_break_hnr,
                    use_upload,
                    use_bonus,
                    bonus_cutoff,
                    &magic,
                )
            } else {
                vec![]
            };
            let space_set: HashSet<usize> = space_del.iter().copied().collect();
            // ② 槽外零魔力零上传僵尸：含 passive、**不依赖容量压力**,每轮封顶 PRUNE_CAP_PER_CYCLE 逐轮收敛。
            let mut zombie_del: Vec<usize> = if dl.prune_out_of_slot_regulars {
                scoring::select_slot_prune(
                    managed,
                    bonus_cutoff,
                    scoring::ZOMBIE_UPLOAD_KEEP,
                    scoring::ZOMBIE_PROTECT_RECENT_SECS,
                    acct.allow_break_hnr,
                    PRUNE_CAP_PER_CYCLE,
                    &magic,
                )
            } else {
                vec![]
            };
            zombie_del.retain(|i| !space_set.contains(i));
            // ③ 冷种换热种：**仅偏好上传的下载器(prefer_upload) 且 已接近容量上限**才触发。
            // 上行满速靠「广度」——同时有 leecher 的种越多、上传连接越多。故**有空位时绝不删冷种**（冷种可能
            // 稍后回暖；删了反而缩小可服务池、损广度），只在**盒已接近装满、需要腾位换更热的种**时才 swap：
            // 删当前无人下(leechers==0)+几乎不产上传+做种≥24h 的冷种。官方/H&R/受保护/新种排除,每轮封顶。
            // 「接近装满」两条任一：①托管字节 ≥ capacity_cap × COLD_ROTATE_FULLNESS_PCT；
            // ②**种子数逼近该下载器 active 上限**（qBit 队列 max_active_*，从下载器实时读；扣 buffer 贴边）——
            // well404 常见 byte 才 78% 却已 89/90 卡满，纯字节门永不触发、满手冷种换不掉，故必须补 count 门。
            let byte_full = dl
                .capacity_cap
                .map(|cap| {
                    let used: u64 = managed.iter().map(|m| m.size_bytes).sum();
                    cap > 0 && used as f64 >= cap as f64 * COLD_ROTATE_FULLNESS_PCT
                })
                .unwrap_or(false);
            // 种子数上限仅上传盒需要（魔力盒靠多持种赚魔力,绝不按种数删）——顺带只对上传盒发这次读 prefs 请求。
            let count_full = if is_upload_box {
                match client.active_torrent_limit().await {
                    Ok(Some(lim)) if lim > 0 => {
                        dl_total_count.get(di).copied().unwrap_or(0) + COLD_ROTATE_COUNT_BUFFER
                            >= lim
                    }
                    _ => false,
                }
            } else {
                false
            };
            let near_full = byte_full || count_full;
            let cold_set: HashSet<usize> =
                space_set.iter().chain(zombie_del.iter()).copied().collect();
            let mut cold_del: Vec<usize> = if near_full && is_upload_box {
                scoring::select_cold_rotation(
                    managed,
                    scoring::FORCE_SEED_IDLE_BPS,
                    scoring::ZOMBIE_UPLOAD_KEEP,
                    scoring::COLD_ROTATE_PROTECT_RECENT_SECS,
                    acct.allow_break_hnr,
                    COLD_ROTATE_CAP_PER_CYCLE,
                )
            } else {
                vec![]
            };
            cold_del.retain(|i| !cold_set.contains(i));

            // 删除清单：空间压力在前、僵尸、冷种换热种在后,各带原因。
            let del_list: Vec<(usize, &'static str)> = space_del
                .iter()
                .map(|&i| (i, "空间压力"))
                .chain(zombie_del.iter().map(|&i| (i, "槽外零魔力零上传")))
                .chain(cold_del.iter().map(|&i| (i, "冷种换热种(无人下·不上传)")))
                .collect();
            let to_delete: HashSet<usize> = del_list.iter().map(|(i, _)| *i).collect();

            // dry-run 预览：待删在前,其余按保留分展示;最多 20 条。
            let mut shown: Vec<usize> = del_list.iter().map(|(i, _)| *i).collect();
            for i in 0..managed.len() {
                if !to_delete.contains(&i) {
                    shown.push(i);
                }
            }
            for &i in shown.iter().take(20) {
                let m = &managed[i];
                let uv = scoring::upload_value(m);
                let bv = scoring::bonus_value_slotted(m, bonus_cutoff, &magic);
                preview.push(ReclaimItem {
                    account_id: acct.id.clone(),
                    downloader_id: dl_id.clone(),
                    info_hash: m.info_hash.clone(),
                    name: m.name.clone(),
                    size_bytes: m.size_bytes,
                    value_per_gb: uv.max(bv),
                    reason: if let Some((_, r)) = del_list.iter().find(|(j, _)| *j == i) {
                        format!("{r}待删（上行 {:.2} / 槽感知魔力 {:.2}）", uv, bv)
                    } else {
                        format!("保留（上行 {:.2} / 槽感知魔力 {:.2}）", uv, bv)
                    },
                    would_delete: to_delete.contains(&i),
                });
            }

            if !dry_run {
                let mut freed = 0u64;
                let mut done = 0usize;
                for (i, reason) in &del_list {
                    let m = &managed[*i];
                    if let Err(e) = client.delete(&m.info_hash, true).await {
                        self.state.log("error", format!("删除失败 {}: {e}", m.name));
                    } else {
                        self.state
                            .log("warn", format!("已回收(真删) {}（{reason}）", m.name));
                        freed += m.size_bytes;
                        done += 1;
                        self.state
                            .audit("delete", format!("{}:{}:{}", acct.id, dl_id, m.torrent_id))
                            .await;
                        // 冷却：被回收删掉的种 24h 内不重新准入。
                        self.state
                            .mark_recent(
                                &acct.id,
                                &m.torrent_id,
                                crate::state::RecentKind::EvictDeleted,
                            )
                            .await;
                        self.state.notify(
                            Notification::new(NotifKind::TorrentDeleted, now)
                                .var("name", &m.name)
                                .var("size_gb", format!("{:.2}", m.size_gb))
                                .var("reason", *reason),
                        );
                    }
                }
                if done > 0 {
                    self.state.notify(
                        Notification::new(NotifKind::ReclaimExecuted, now)
                            .var("count", done.to_string())
                            .var("freed_gb", format!("{:.2}", freed as f64 / 1_073_741_824.0)),
                    );
                }
            }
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
        let (dl_clients, site_adapter): (
            Vec<(String, Arc<dyn Downloader>)>,
            Arc<dyn autopt_site::SiteAdapter>,
        ) = {
            let accounts = self.state.accounts.read().await;
            let Some(rt) = accounts.iter().find(|a| a.id == account_id) else {
                return Ok(());
            };
            (
                rt.downloaders
                    .iter()
                    .map(|d| (d.id.clone(), d.client.clone()))
                    .collect(),
                rt.site.clone(),
            )
        };
        let magic = site_adapter.magic_model();
        // 取账号 + 站点类型配置（分享率保护 + 魔力保活强制做种用）。
        let (acct_cfg, site_cfg, t3_secs) = {
            let cfg = self.state.config.read().await;
            let a = cfg.account(account_id).cloned();
            let s = a.as_ref().and_then(|a| cfg.site_type(&a.kind).cloned());
            (a, s, cfg.global.refresh.clamped().t3_secs)
        };
        // 文件优化按 ~T3 频率、按 hash 轮转分摊(每分钟处理 1/N 的种,每种约每 T3 访问一次),避免每轮全量 files() 请求、
        // 也避免 availability 抖动频繁改优先级。桶数=T3/60(≥1),当前桶=(now/60)%桶数;重启安全,无内存态。
        let fopt_buckets = (t3_secs / 60).max(1) as u64;
        let fopt_now_bucket = (now as u64 / 60) % fopt_buckets;
        // 全站限免窗口是否生效（本站点类型）：窗口内**一切皆免费**——不得把个体 free_until 已过期的种当"免费到期"
        // 停载或转付费(那是全站免费下的误判)；应视为免费、强制下载（规则4）。
        let fw_active = site_cfg
            .as_ref()
            .map(|s| s.free_window.clamped().active_at(now))
            .unwrap_or(false);
        // 距限免窗口结束剩余秒数（不在窗口内=None）——用于「临期停载下不完的在下种、腾带宽给下得完的」。
        let fw_remaining = site_cfg
            .as_ref()
            .and_then(|s| s.free_window.clamped().remaining_at(now));
        // 分享率保护 + 付费下载门控：非免费种仅当 allow_paid_download 且分享率达标且上传冗余达标
        // 才允许继续下载（同 scan 口径，含规则1.5 冗余门）。
        // 生效下限（软件地板 2.0）：无账号配置时也按地板算（保守——没有配置就没有付费下载的理由）。
        let min_ratio = acct_cfg
            .as_ref()
            .map(|a| a.paid_min_ratio_eff())
            .unwrap_or(autopt_core::paid_protection::PAID_MIN_RATIO_FLOOR);
        let allow_paid = acct_cfg
            .as_ref()
            .map(|a| a.allow_paid_download)
            .unwrap_or(false);
        let cur_ratio = self
            .state
            .account_ratio
            .read()
            .await
            .get(account_id)
            .copied();
        // 规则2 用账号累计上传/下载（读后台 5min 缓存；冷启动为 (0,0)→ U=0 恒不误判可续下，保守）。
        let (acct_up, acct_dl) = self
            .state
            .account_profile
            .read()
            .await
            .get(account_id)
            .map(|p| (p.uploaded, p.downloaded))
            .unwrap_or((0, 0));
        // 冗余门（规则1.5）：profile 缓存冷（U=D=0）时不据此误停在下种——只有拿到真实数据且冗余不足才收紧。
        let surplus_bytes = (acct_cfg
            .as_ref()
            .map(|a| a.paid_min_surplus_gb)
            .unwrap_or(100.0)
            .max(0.0)
            * 1_073_741_824.0) as u64;
        let surplus_ok = (acct_up == 0 && acct_dl == 0)
            || autopt_core::paid_protection::paid_surplus_ok(acct_up, acct_dl, surplus_bytes);
        let paid_ok =
            allow_paid && cur_ratio.map(|r| r >= min_ratio).unwrap_or(false) && surplus_ok;
        // 被移除检测的轮转基准：非可疑做种种按此每分钟抽查 1/N，~N 分钟遍历一遍（有界，不给下载器造成风暴）。
        const REMOVED_SWEEP_BUCKETS: u64 = 15;
        let sweep_now = (now / 60).rem_euclid(REMOVED_SWEEP_BUCKETS as i64) as u64;
        // 死种检测参数(经验常量,后续可外置)。
        let dead_cfg = autopt_core::deadseed::DeadParams::default();
        let fopt_params = autopt_core::file_opt::FileOptParams::default();
        // —— 「关高可用文件」的魔力硬边界预备:若本账号任一下载器开启 ReorderAndDeselect,
        // 预先按**账号级**(全下载器在管 + 非托管做种一起排名)算 50 魔力槽 cutoff,并组装 hash→在管视图,
        // 供文件优化用 scoring::magic_retainable(下满后是否仍值得作魔力种)判定能否关文件——替代写死的
        // 「官方||≥30GiB」阈值。冷启动(<50 非官方,cutoff=0)→ 恒判可留 → 不关任何文件。仅开启时才付出这次组装。
        let deselect_any = acct_cfg
            .as_ref()
            .map(|a| {
                dl_clients.iter().any(|(id, _)| {
                    a.downloader(id)
                        .map(|d| d.file_optimize.deselect_enabled())
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        let (mv_by_hash, bonus_cutoff): (HashMap<String, ManagedView>, f64) =
            if let (true, Some(acct), Some(st)) =
                (deselect_any, acct_cfg.as_ref(), site_cfg.as_ref())
            {
                let tracker_hosts = site_adapter.tracker_hosts();
                let mut all_managed: Vec<ManagedView> = vec![];
                let mut nonmanaged = 0usize;
                let mut map: HashMap<String, ManagedView> = HashMap::new();
                for (dl_id, client) in &dl_clients {
                    let Some(dl) = acct.downloader(dl_id) else {
                        continue;
                    };
                    let Ok(list) = client.list().await else {
                        continue;
                    };
                    let idx = self
                        .state
                        .dl_cache
                        .update_tracker_index(account_id, dl_id, &list, tracker_hosts)
                        .await;
                    let mut managed = assemble::assemble(
                        &list,
                        &acct.kind,
                        &Self::assemble_params(acct, dl, st, idx.same_site.clone()),
                        site_adapter.as_ref(),
                    );
                    for m in &mut managed {
                        if !m.torrent_id.is_empty() {
                            if let Some(si) = self
                                .state
                                .dl_cache
                                .get_site(account_id, &m.torrent_id)
                                .await
                            {
                                m.seeders = si.seeders;
                                m.leechers = si.leechers;
                                m.official = si.official;
                                if si.created_at > 0 {
                                    m.age_secs = (now - si.created_at).max(0);
                                }
                            }
                        }
                    }
                    nonmanaged += assemble::nonmanaged_same_site(&list, &idx.same_site).0;
                    for m in &managed {
                        map.insert(m.info_hash.clone(), m.clone());
                    }
                    all_managed.extend(managed);
                }
                let cutoff = scoring::regular_slot_cutoff(
                    &all_managed,
                    magic.regular_slot_cap,
                    nonmanaged,
                    &magic,
                );
                (map, cutoff)
            } else {
                (HashMap::new(), 0.0)
            };
        for (dl_id, client) in &dl_clients {
            // 列表失败绝不当空表继续——否则下方孤儿标签清理会把所有 autopt 标签当孤儿全局删掉。跳过本下载器本轮。
            let list = match client.list().await {
                Ok(l) => l,
                Err(e) => {
                    self.state.log(
                        "warn",
                        format!("账号 {account_id} 下载器 {dl_id} 列表获取失败，跳过本轮监控: {e}"),
                    );
                    continue;
                }
            };
            let idx = self
                .state
                .dl_cache
                .update_tracker_index(account_id, dl_id, &list, site_adapter.tracker_hosts())
                .await;
            // 死种检测所需:下载器公平份额速度 = 下载限速/(在下数+1)(复刻 free_window_fits 的 comp+1 均分);
            // 全局健康门:本下载器当前有下载速率才做死种删除,防我方网络/下载器故障致全体零速时误删。
            let dl_spd = client.speed_info().await.ok().flatten();
            let active_dl = list.iter().filter(|t| is_actively_downloading(t)).count() as u64;
            let fair_bps: Option<u64> = dl_spd
                .as_ref()
                .and_then(|s| s.dl_limit)
                .map(|lim| lim / (active_dl + 1));
            let dl_healthy = dl_spd.as_ref().map(|s| s.dl_speed > 0).unwrap_or(false);
            // 当前仍贴在某个种子上的标签集合（清理孤儿定义时据此判断是否还在用）。
            let mut in_use: HashSet<String> = HashSet::new();
            // 本轮自动删除封顶，避免站点/tracker 抽风时一轮误删大量种。
            let mut deletes_this_cycle = 0usize;
            const MAX_AUTO_DELETE_PER_CYCLE: usize = 5;
            for t in &list {
                for tg in &t.tags {
                    in_use.insert(tg.clone());
                }
                // 仅处理本站 autopt 托管种；混挂下载器里的其他站点种子只计入全局带宽/标签占用，不改不删。
                if !idx.same_site.contains(&t.hash) || !t.tags.iter().any(|x| x == tags::ROOT) {
                    continue;
                }
                let tid = tags::resolve_tid(&t.comment, &t.tags);

                // —— 异常①：被站点移除的死种 → 自动删除释放空间（全自动，不依赖人工）——
                // 查 tracker 的条件：可疑状态(出错/缺文件/停滞下载) 或 轮转抽查命中（覆盖被移除的**已完成做种**种，
                // ~15 分钟遍历一遍，有界不风暴）。每轮删除封顶，防站点抽风误删。tracker 判定保守(仅明确未注册)。
                let suspect = matches!(t.state.as_str(), "error" | "missingFiles" | "stalledDL");
                let sweep_hit = t.hash.bytes().fold(0u64, |a, b| a.wrapping_add(b as u64))
                    % REMOVED_SWEEP_BUCKETS
                    == sweep_now;
                if (suspect || sweep_hit) && deletes_this_cycle < MAX_AUTO_DELETE_PER_CYCLE {
                    if let Ok(true) = client.is_unregistered(&t.hash).await {
                        self.state.log("warn", format!(
                            "账号 {account_id} 种子被站点移除(tracker 未注册)，自动删除释放空间：{}", t.name));
                        if let Err(e) = client.delete(&t.hash, true).await {
                            self.state
                                .log("error", format!("删除被移除种失败 {}: {e}", t.name));
                        } else {
                            deletes_this_cycle += 1;
                            self.state
                                .audit("delete", format!("{account_id}:{dl_id}:removed:{}", t.name))
                                .await;
                        }
                        continue;
                    }
                }

                // —— 折扣档标签核验/补打/改档（每种应恰有一个 dlrate_*；缺失=异常，据站点当前折扣补打）——
                // 站点缓存的当前折扣（近 3h 内采样才采信）；含旧 free_until 迁移为 dlrate_free_<ts>。
                let si = if let Some(tid) = &tid {
                    self.state.dl_cache.get_site(account_id, tid).await
                } else {
                    None
                };
                let cache_dlrate = si
                    .as_ref()
                    .filter(|s| s.seen_at > 0 && now - s.seen_at < 3 * 3600 && !s.dlrate.is_empty())
                    .map(|s| s.dlrate.clone());
                let cur_dlrate = tags::parse_dlrate(&t.tags).map(|s| s.to_string());
                // 新鲜站点缓存优先；否则沿用当前档，但**已到期的免费**(dlrate_free_<过期ts>)在
                // 无缓存确认时保守改判为 dlrate_full——免费已结束、再下载即消耗下载量，须转付费档以进入付费生命周期(规则2)，
                // 否则会永久卡在"过期免费·停载"既不删也不续（Motown 类）。若种子实际被续免费，扫描/限免搜索会刷新缓存改回。
                let desired_dlrate = cache_dlrate
                    .clone()
                    .or_else(|| match cur_dlrate.as_deref() {
                        // 限免窗口内不转 full（全站免费，个体到期无意义）；仅窗口外的已到期免费才保守转 full。
                        Some(d)
                            if !fw_active
                                && tags::dlrate_is_free(d)
                                && tags::dlrate_expiry(d).map(|ts| now >= ts).unwrap_or(false) =>
                        {
                            Some("dlrate_full".to_string())
                        }
                        other => other.map(|s| s.to_string()),
                    });
                if let Some(desired) = &desired_dlrate {
                    if cur_dlrate.as_deref() != Some(desired.as_str()) {
                        // 换档：移除旧 dlrate_* 档标签，加新 dlrate。
                        let rm: Vec<String> = t
                            .tags
                            .iter()
                            .filter(|x| x.starts_with(tags::DLRATE_PREFIX))
                            .cloned()
                            .collect();
                        if !rm.is_empty() {
                            let _ = client.remove_tags(std::slice::from_ref(&t.hash), &rm).await;
                        }
                        let _ = client
                            .add_tags(std::slice::from_ref(&t.hash), std::slice::from_ref(desired))
                            .await;
                        self.state.log(
                            "info",
                            format!(
                                "账号 {account_id} 折扣档更新 {}：{} → {desired}",
                                t.name,
                                cur_dlrate.as_deref().unwrap_or("无")
                            ),
                        );
                    }
                    in_use.insert(desired.clone());
                }
                let eff = desired_dlrate.as_deref();
                let free_ts = eff.and_then(tags::dlrate_expiry);
                let is_free_tag = eff.map(tags::dlrate_is_free).unwrap_or(false);
                // 免费到期(留 grace 提前)且未下完 → 停下载保上传，待缓存/扫描核验改档（既有方案的通用化）。
                // 限免窗口内**永不判到期**（全站免费，个体 free_until 无意义）→ 免费种照常强制下载（规则4）。
                let free_expired = !fw_active
                    && is_free_tag
                    && free_ts.map(|ts| now >= ts - MONITOR_GRACE).unwrap_or(false);
                // 付费(消耗下载量)=有明确**非免费**档标签(half/full/pct30)。缺标签 / 未过期免费 → 绝不当付费、
                // 绝不盲目限速（正是之前把免费种误当非免费限速的根因所在）。
                let is_paid = eff.map(|d| !tags::dlrate_is_free(d)).unwrap_or(false);

                // —— 规则2：付费种因分享率保护被停载后的生命周期（进度<50% 删止损 / ≥50%且下完不破1 续下 / 否则维持停载交回收按魔力删留）——
                // 稳健性：付费(有非免费档) **或** 已被 autopt 限速但档位标签丢失、且非确认免费(异常滞留种)——都按付费暂停处理，
                // 否则档位丢失的付费种会永久卡在 THROTTLED 既不删也不续（Motown 类边角）。免费种因 !is_free_tag 排除。
                let throttled_now = t.tags.iter().any(|x| x == tags::THROTTLED);
                let treat_paused_paid = t.progress < 1.0
                    && !paid_ok
                    && !free_expired
                    && (is_paid || (throttled_now && !is_free_tag));
                let mut paid_resume = false;
                if treat_paused_paid {
                    use autopt_core::paid_protection::PaidPausedDecision as D;
                    match autopt_core::paid_protection::decide_paused_paid(
                        t.progress,
                        t.remaining_bytes(),
                        acct_up,
                        acct_dl,
                    ) {
                        D::DeleteLowProgress => {
                            if deletes_this_cycle < MAX_AUTO_DELETE_PER_CYCLE
                                && client.delete(&t.hash, true).await.is_ok()
                            {
                                deletes_this_cycle += 1;
                                self.state.log("warn", format!(
                                    "账号 {account_id} 删除低进度付费暂停种 {}（进度 {:.0}% < 50%，规则2止损）", t.name, t.progress * 100.0));
                                self.state
                                    .audit(
                                        "delete",
                                        format!("{account_id}:{dl_id}:paused_paid_low_progress"),
                                    )
                                    .await;
                                // 冷却：止损删掉的付费种 24h 内不重新准入（重加=再白耗一次下载量）。
                                if let Some(tid) = &tid {
                                    self.state
                                        .mark_recent(
                                            account_id,
                                            tid,
                                            crate::state::RecentKind::StopLossDeleted,
                                        )
                                        .await;
                                }
                                self.state.notify(
                                    Notification::new(NotifKind::TorrentDeleted, now)
                                        .var("name", &t.name)
                                        .var(
                                            "size_gb",
                                            format!("{:.2}", t.size as f64 / 1_073_741_824.0),
                                        )
                                        .var("reason", "付费暂停·低进度止损"),
                                );
                            }
                            continue; // 已删（或达删除封顶留待下轮）→ 跳过该种其余处理
                        }
                        D::Resume => {
                            paid_resume = true; // 进度≥50% 且下完后分享率仍≥1 → 放它下完（即便当前 ratio<min_ratio）
                            self.state.log("info", format!(
                                "账号 {account_id} 续下付费种 {}（进度 {:.0}%，下完后分享率仍≥1）", t.name, t.progress * 100.0));
                        }
                        D::EvaluateByScore => {} // 维持停载；交回收按魔力评分删/留（上传增长后下轮可能转续下）
                    }
                }

                let was_throttled = throttled_now;
                // —— 限免临期收尾：正在下但**明显下不完**（剩余/下速 > 窗口剩余×1.5、进度<90%）的种 → 停载腾带宽给下得完的。
                // 本地数据、每 tick、**停载可逆**（≠删除，不丢已下字节、不被 scan 重新加回）。**sticky**：一旦因窗口停载，
                // 窗口内保持（否则限速使下速→0→判定翻转 flip-flop）；起始判定要求实测下速>0，避免 piece 边界瞬时零速误杀。
                let window_wont_finish = fw_remaining
                    .map(|rem| {
                        if t.progress >= 0.9 || rem <= 0 {
                            return false;
                        }
                        if was_throttled {
                            return true;
                        }
                        t.dlspeed > 0
                            && (t.remaining_bytes() as f64 / t.dlspeed as f64) > rem as f64 * 1.5
                    })
                    .unwrap_or(false);
                // 需停载：① 免费到期未下完(停载保上传待核验)；② 非免费未下完但不允许付费下载 / 分享率不达标
                //（含 min_ratio=0 且 allow_paid_download=false 的默认场景——绝不擅自替用户产生付费下载量）；
                // ③ 限免临期明显下不完（腾带宽）。规则2 续下(paid_resume)覆盖付费种。
                let need_pause = (need_download_pause(is_paid, free_expired, t.progress, paid_ok)
                    || window_wont_finish)
                    && !paid_resume;
                if need_pause {
                    // 转变式(仅未限速→需限速时动作+记日志)，避免每轮重复限速刷屏。
                    if !was_throttled {
                        let reason = if window_wont_finish {
                            "限免临期明显下不完，停载腾带宽给下得完的种".to_string()
                        } else if free_expired {
                            "免费到期未下完，停载保上传待核验".to_string()
                        } else {
                            format!(
                                "分享率 {} 跌破下限 {:.2}，暂停非免费种下载",
                                cur_ratio
                                    .map(|r| format!("{r:.2}"))
                                    .unwrap_or_else(|| "未知".into()),
                                min_ratio
                            )
                        };
                        self.state.log(
                            "warn",
                            format!(
                                "账号 {account_id} {reason}：{}（已下 {:.0}%，保留上传）",
                                t.name,
                                t.progress * 100.0
                            ),
                        );
                        if client.set_download_limit(&t.hash, 1).await.is_ok() {
                            let _ = client
                                .add_tags(
                                    std::slice::from_ref(&t.hash),
                                    &[tags::THROTTLED.to_string()],
                                )
                                .await;
                        }
                    }
                    in_use.insert(tags::THROTTLED.to_string());
                } else if was_throttled {
                    // 不再需要限速(免费/分享率恢复/已下完) → 解除限速清标记（否则永久卡 1B/s）。
                    if client.set_download_limit(&t.hash, 0).await.is_ok() {
                        let _ = client
                            .remove_tags(
                                std::slice::from_ref(&t.hash),
                                &[tags::THROTTLED.to_string()],
                            )
                            .await;
                        self.state
                            .log("info", format!("账号 {account_id} 解除下载限速 {}", t.name));
                    }
                }

                // —— 死种检测：加种后长期下不动(零下载/过慢/无完整源)、下不完(=0魔力,毫无意义)的种 → 删除释放空间 ——
                // 硬排除门:仅对未完成托管种判死;被我方暂停限速/受保护/排队校验搬运 一律排除。
                // **未完成种的上传量不作保留理由**(未下完=0魔力,魔力种不追求上传,途中零星上传无意义)。
                // 计时用**种子加种时刻 added_on**(下载器持久值,重启后照样能算龄,绝不用内存计数);健康门 dl_healthy 防我方故障误删。
                let dead_excluded = t.progress >= 1.0
                    || need_pause
                    || paid_resume
                    || throttled_now
                    || free_expired
                    || t.tags.iter().any(|x| x == tags::PROTECTED)
                    || matches!(
                        t.state.as_str(),
                        "queuedDL"
                            | "checkingDL"
                            | "checkingUP"
                            | "checkingResumeData"
                            | "moving"
                            | "allocating"
                            | "pausedDL"
                            | "stoppedDL"
                    );
                if dl_healthy && !dead_excluded && deletes_this_cycle < MAX_AUTO_DELETE_PER_CYCLE {
                    let age_secs = if t.added_on > 0 {
                        (now - t.added_on).max(0)
                    } else {
                        0
                    };
                    let seen_age = if t.seen_complete > 0 {
                        Some((now - t.seen_complete).max(0))
                    } else {
                        None
                    };
                    let swarm = autopt_core::deadseed::SwarmInfo {
                        seeders: t.seeders,
                        availability: t.availability,
                        seen_complete_age_secs: seen_age,
                    };
                    let verdict = autopt_core::deadseed::verdict(
                        t.size,
                        t.downloaded,
                        t.uploaded,
                        t.progress,
                        age_secs,
                        t.dlspeed,
                        t.upspeed,
                        &t.state,
                        fair_bps,
                        swarm,
                        &dead_cfg,
                    );
                    // autopt:partial 种是**故意保留低可用文件**的部分下载种,只豁免「可用性类」死因(无源 C / 低可用闲置 D)——
                    // 那正是它主动保留稀缺文件的形态;但仍受「零下载 A / 过慢 B」约束(已选文件也下不动=真僵尸,不能永久免死)。
                    use autopt_core::deadseed::Verdict as DV;
                    let is_partial = t.tags.iter().any(|x| x == tags::PARTIAL);
                    let dead = verdict.is_dead()
                        && !(is_partial
                            && matches!(verdict, DV::DeadNoSource | DV::DeadIdleLowAvail));
                    if dead && client.delete(&t.hash, true).await.is_ok() {
                        deletes_this_cycle += 1;
                        self.state.log("warn", format!(
                            "账号 {account_id} 删除死种 {}（{:.1}GiB，加种 {:.1}h、已下 {:.1}%、做种 {}、完整度 {:.2}、{}）",
                            t.name, t.size as f64 / 1_073_741_824.0, age_secs as f64 / 3600.0,
                            t.progress * 100.0, t.seeders, t.availability, verdict.reason()));
                        self.state
                            .audit(
                                "delete",
                                format!("{account_id}:{dl_id}:{}:{}", verdict.reason(), t.name),
                            )
                            .await;
                        // 短冷却（6h）：死种删除后别立刻重加；源恢复后（隔天）仍允许再试（实证有成功先例）。
                        if let Some(tid) = &tid {
                            self.state
                                .mark_recent(account_id, tid, crate::state::RecentKind::DeadDeleted)
                                .await;
                        }
                        self.state.notify(
                            Notification::new(NotifKind::TorrentDeleted, now)
                                .var("name", &t.name)
                                .var("size_gb", format!("{:.2}", t.size as f64 / 1_073_741_824.0))
                                .var("reason", "死种·下不动占坑"),
                        );
                        continue; // 已删 → 跳过该种其余处理
                    }
                }

                // —— 下载队列绕过：应下载的未完成种 force-start，绕过 qBit 下载队列（大量做种种时新种否则被排成
                // queuedDL 卡住）。转变式：下完 / 需停载即撤销强制（交回队列，做种保活由 force-seed 另行决定）。
                let has_dlforce = t.tags.iter().any(|x| x == tags::DLFORCE);
                let should_download = t.progress < 1.0 && !need_pause;
                if should_download {
                    if !has_dlforce {
                        let _ = client
                            .set_force_start(std::slice::from_ref(&t.hash), true)
                            .await;
                        let _ = client
                            .add_tags(std::slice::from_ref(&t.hash), &[tags::DLFORCE.to_string()])
                            .await;
                    }
                    in_use.insert(tags::DLFORCE.to_string());
                } else if has_dlforce {
                    let _ = client
                        .set_force_start(std::slice::from_ref(&t.hash), false)
                        .await;
                    let _ = client
                        .remove_tags(std::slice::from_ref(&t.hash), &[tags::DLFORCE.to_string()])
                        .await;
                }

                // —— 文件级下载优化(按可用性;仅 qBit + 无 H&R 站 + 未完成;~T3 频率按 hash 轮转分摊)——
                // 所有种:优先下低可用文件(rarest-first,加速冷门大种完成、更平滑);
                // 刷上行且无魔力潜力(小/非官)的种:额外关掉高可用文件、只下稀缺子集抢上传(打 autopt:partial 豁免死种)。
                if let (Some(acct), Some(st)) = (acct_cfg.as_ref(), site_cfg.as_ref()) {
                    let dlc = acct.downloader(dl_id);
                    let fopt = dlc.map(|d| (d.file_optimize, d.kind == "qbittorrent"));
                    let hash_bucket =
                        t.hash.bytes().fold(0u64, |a, b| a.wrapping_add(b as u64)) % fopt_buckets;
                    // 重排门:仅 qBit + 未完成 + 轮转命中 + 非protected + 下载态。重排绝不关文件,H&R 站也安全,故不设 min_seed_secs 门。
                    let fopt_gate = fopt
                        .map(|(m, is_qbit)| m.reorder_enabled() && is_qbit)
                        .unwrap_or(false)
                        && t.progress < 1.0
                        && hash_bucket == fopt_now_bucket
                        && !t.tags.iter().any(|x| x == tags::PROTECTED)
                        && matches!(
                            t.state.as_str(),
                            "downloading" | "stalledDL" | "metaDL" | "forcedDL"
                        );
                    if fopt_gate {
                        let is_upload = t.tags.iter().any(|x| x == tags::UPLOAD);
                        // 关文件仅在:该下载器开 ReorderAndDeselect + **该下载器不是"仅魔力种"下载器**
                        // (accepts=BonusOnly 的下载器专收魔力种,魔力种要求全部下完,绝不关文件——硬条件)
                        // + 无 H&R 站(关文件=永不 100% 完整,H&R 会重罚) + 该种是刷上行
                        // + 「下满后也无魔力前途」(magic_retainable=false,复用账号级 50 槽,替代写死阈值)。
                        // 拿不到在管视图 → fail-closed 不关(偏保魔力)。
                        let allow_deselect =
                            fopt.map(|(m, _)| m.deselect_enabled()).unwrap_or(false)
                                && dlc
                                    .map(|d| d.accepts != crate::config::Accepts::BonusOnly)
                                    .unwrap_or(false)
                                && acct.min_seed_secs(st) == 0
                                && is_upload
                                && mv_by_hash
                                    .get(&t.hash)
                                    .map(|mv| !scoring::magic_retainable(mv, bonus_cutoff, &magic))
                                    .unwrap_or(false);
                        if let Ok(entries) = client.files(&t.hash).await {
                            if !entries.is_empty() {
                                let states: Vec<autopt_core::file_opt::FileState> = entries
                                    .iter()
                                    .map(|f| autopt_core::file_opt::FileState {
                                        index: f.index,
                                        availability: f.availability,
                                        progress: f.progress,
                                        size: f.size,
                                        priority: f.priority,
                                    })
                                    .collect();
                                let changes = autopt_core::file_opt::plan_file_priorities(
                                    &states,
                                    &fopt_params,
                                    allow_deselect,
                                );
                                if !changes.is_empty() {
                                    let mut by_prio: std::collections::BTreeMap<u32, Vec<u32>> =
                                        std::collections::BTreeMap::new();
                                    for c in &changes {
                                        by_prio.entry(c.priority).or_default().push(c.index);
                                    }
                                    for (prio, idxs) in &by_prio {
                                        let _ =
                                            client.set_file_priorities(&t.hash, idxs, *prio).await;
                                    }
                                    self.state.log(
                                        "info",
                                        format!(
                                            "账号 {account_id} 文件优化 {} @ {}: {} 项(关文件={})",
                                            t.name,
                                            dl_id,
                                            changes.len(),
                                            allow_deselect
                                        ),
                                    );
                                }
                                // PARTIAL:最终是否仍有被关闭(priority 0)的未完成文件 → 据此打/撤标签(死种检测据此豁免)。
                                let has_off = entries.iter().any(|f| {
                                    let fp = changes
                                        .iter()
                                        .find(|c| c.index == f.index)
                                        .map(|c| c.priority)
                                        .unwrap_or(f.priority);
                                    f.progress < 1.0 && fp == 0
                                });
                                let had_partial = t.tags.iter().any(|x| x == tags::PARTIAL);
                                if has_off && !had_partial {
                                    let _ = client
                                        .add_tags(
                                            std::slice::from_ref(&t.hash),
                                            &[tags::PARTIAL.to_string()],
                                        )
                                        .await;
                                } else if !has_off && had_partial {
                                    let _ = client
                                        .remove_tags(
                                            std::slice::from_ref(&t.hash),
                                            &[tags::PARTIAL.to_string()],
                                        )
                                        .await;
                                }
                                if has_off {
                                    in_use.insert(tags::PARTIAL.to_string());
                                }
                            }
                        }
                    }
                }
            }

            // —— 魔力保活：强制做种 N 个高魔力低上传种（绕过下载器队列，防其被排队停种丢魔力）——
            // 仅对**已完成 + autopt 托管**的做种生效；只 force-start(不碰下载)，与 free/paid 逻辑互不干扰。
            if let (Some(acct), Some(st)) = (acct_cfg.as_ref(), site_cfg.as_ref()) {
                if let Some(dlc) = acct.downloader(dl_id) {
                    let n = (dlc.force_seed_top_n as usize).min(100);
                    // 已完成种子的 info_hash 集合（assemble 不带 progress，从 list 取）。
                    // **排除 autopt:partial 种**:它关掉了部分文件,即便 qBit progress=1.0,站点眼中并非 100% 完整种、
                    // 恒产 0 魔力——不该占用「魔力保活」名额(它的做种理由是上传,不是魔力)。
                    let complete: HashSet<String> = list
                        .iter()
                        .filter(|t| t.progress >= 1.0 && !t.tags.iter().any(|x| x == tags::PARTIAL))
                        .map(|t| t.hash.clone())
                        .collect();
                    // 在管视图 + 站点缓存补全 seeders/official（魔力算准）。
                    let mut managed = assemble::assemble(
                        &list,
                        &acct.kind,
                        &Self::assemble_params(acct, dlc, st, idx.same_site.clone()),
                        site_adapter.as_ref(),
                    );
                    for m in &mut managed {
                        if let Some(si) = self
                            .state
                            .dl_cache
                            .get_site(account_id, &m.torrent_id)
                            .await
                        {
                            m.seeders = si.seeders;
                            m.leechers = si.leechers;
                            m.official = si.official;
                            if si.created_at > 0 {
                                m.age_secs = (crate::util::now_secs() - si.created_at).max(0);
                            }
                        }
                    }
                    managed.retain(|m| complete.contains(&m.info_hash));
                    let desired: HashSet<String> = scoring::select_force_seed(&managed, n, &magic)
                        .into_iter()
                        .map(|i| managed[i].info_hash.clone())
                        .collect();
                    // 当前被我们标记为强制做种的（autopt:forced）。
                    let forced_now: HashSet<String> = list
                        .iter()
                        .filter(|t| idx.same_site.contains(&t.hash))
                        .filter(|t| t.tags.iter().any(|x| x == tags::FORCED))
                        .map(|t| t.hash.clone())
                        .collect();
                    // 需新强制：在 desired、尚未标记。
                    for h in desired.difference(&forced_now) {
                        let _ = client.set_force_start(std::slice::from_ref(h), true).await;
                        let _ = client
                            .set_share_limits(std::slice::from_ref(h), -1.0, -1, -1)
                            .await; // 不被分享限制停种
                        if dlc.force_seed_upload_limit_bps > 0 {
                            let _ = client
                                .set_upload_limit(h, dlc.force_seed_upload_limit_bps as i64)
                                .await;
                        }
                        let _ = client
                            .add_tags(std::slice::from_ref(h), &[tags::FORCED.to_string()])
                            .await;
                    }
                    // 需解除：已标记、但不再 desired（含 N=0/关闭→desired 空）。
                    let to_unforce: Vec<String> =
                        forced_now.difference(&desired).cloned().collect();
                    for h in &to_unforce {
                        let _ = client.set_force_start(std::slice::from_ref(h), false).await;
                        let _ = client
                            .set_share_limits(std::slice::from_ref(h), -2.0, -2, -2)
                            .await; // 恢复全局
                        if dlc.force_seed_upload_limit_bps > 0 {
                            let _ = client.set_upload_limit(h, 0).await; // 解除限速
                        }
                        let _ = client
                            .remove_tags(std::slice::from_ref(h), &[tags::FORCED.to_string()])
                            .await;
                    }
                    let newly = desired.difference(&forced_now).count();
                    if newly > 0 || !to_unforce.is_empty() {
                        self.state.log(
                            "info",
                            format!(
                            "账号 {account_id} 魔力保活：强制做种 {} 个高魔力低上传种(+{} / -{})",
                            desired.len(), newly, to_unforce.len()),
                        );
                    }
                    // 强制做种标签可能新增 → 计入 in_use，避免被随后的孤儿清理误删。
                    if !desired.is_empty() {
                        in_use.insert(tags::FORCED.to_string());
                    }
                }
            }

            // 清理 qBit 全局标签表里**所有 autopt 命名空间**的孤儿定义（removeTags / 删种后定义不会自动
            // 消失：`tid:<id>` 每个被删种子残留一个、`free_until:<ts>` 各异，长期堆积大量死标签）。
            // 只动 autopt 自己生成的标签（autopt / autopt:* / tid:* / free_until:*），**绝不碰用户自建标签**。
            // list_tags 默认返回空（不支持全局标签的下载器如 Transmission）→ 自动跳过。
            if let Ok(all) = client.list_tags().await {
                let orphans: Vec<String> = all
                    .into_iter()
                    .filter(|t| tags::is_autopt_owned(t) && !in_use.contains(t))
                    .collect();
                if !orphans.is_empty() {
                    let n = orphans.len();
                    if let Err(e) = client.delete_tags(&orphans).await {
                        self.state.log("error", format!("清理残留标签失败: {e}"));
                    } else {
                        self.state.log(
                            "info",
                            format!("账号 {account_id} 已清理 {n} 个无用残留标签"),
                        );
                    }
                }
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
                ("deep_scan", acct.deep_scan_cron(st).to_string()),
                ("reclaim", acct.reclaim_cron(st).to_string()),
                ("monitor", acct.monitor_cron(st).to_string()),
            ];
            for (job, cron) in jobs {
                // 深挖扫描：空串/非法 cron = 拆分关闭，不排任务（浅扫轮自动回退全量 pass 集）。
                if job == "deep_scan" && crate::cronutil::next_after(&cron, 0).is_none() {
                    continue;
                }
                let key = format!("{}:{}", acct.id, job);
                let mut sched = self.state.schedule.write().await;
                let entry = sched.entry(key.clone()).or_default();
                let due = entry.last == 0
                    || crate::cronutil::next_after(&cron, entry.last)
                        .map(|n| n <= now)
                        .unwrap_or(false);
                if due {
                    entry.last = now;
                    entry.next = crate::cronutil::next_after(&cron, now).unwrap_or(0);
                    drop(sched);
                    use autopt_core::free_window::ScanDepth;
                    if job == "scan" {
                        if let Err(e) = self.scan_account(&acct.id, false, ScanDepth::Shallow).await
                        {
                            self.state
                                .log("error", format!("账号 {} 扫描出错: {e}", acct.id));
                        }
                    } else if job == "deep_scan" {
                        if let Err(e) = self.scan_account(&acct.id, false, ScanDepth::Deep).await {
                            self.state
                                .log("error", format!("账号 {} 深挖扫描出错: {e}", acct.id));
                        }
                    } else if job == "monitor" {
                        if let Err(e) = self.monitor_account(&acct.id).await {
                            self.state
                                .log("error", format!("账号 {} 观察监控出错: {e}", acct.id));
                        }
                    } else if let Err(e) = self.reclaim_account(&acct.id, false).await {
                        self.state
                            .log("error", format!("账号 {} 回收出错: {e}", acct.id));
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

/// 该种子的集群**是否有源可下**（tracker 汇报有完整做种者，或已连 swarm 能拼出完整副本）。
/// availability<0 = 无读数，此时只看 seeders。刚加种未 announce 时二者暂为 0 → 短暂低估 committed，可接受。
fn has_download_source(t: &DlTorrent) -> bool {
    t.seeders > 0 || t.availability >= 1.0
}

/// 是否应停载该托管种的**下载**（保留上传）——纯逻辑，据折扣档判定：
/// ① 免费到期未下完 → 停（保上传，待重新核验改档）；
/// ② 非免费(half/full/pct30)未下完 且 不允许付费下载/分享率不达标(`!paid_ok`) → 停（绝不擅自替用户产生付费下载量）。
/// 免费(未过期)、已下完、或允许付费且分享率达标 → 不停。免费种**永不**因分享率被停（免费下载不计分享率）。
fn need_download_pause(is_paid: bool, free_expired: bool, progress: f64, paid_ok: bool) -> bool {
    let incomplete = progress < 1.0;
    (free_expired && incomplete) || (is_paid && incomplete && !paid_ok)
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
        age_secs: c.age_secs, // 候选种龄(来自站点 createdDate),供魔力时间因子
        magic_eligible: true, // 候选尚未下载,按可产魔力评估
        progress: 1.0,        // 中性默认(候选评分不涉及回收保护)
        download_halted: false,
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
/// 回收 victim 选择时的「官方种有条件保护」上下文(用户策略:官方不占 50 普通槽、永久产魔力,
/// 仅在普通槽未满且普通候选稳态魔力远超官方时才允许删官方保普通)。
#[derive(Clone, Copy)]
pub struct EvictGuard {
    /// 触发回收的候选是否为官方种(官方换官方按常规价值比较,不触发额外保护)。
    pub challenger_official: bool,
    /// 普通候选的「稳态」每GB魔力(已对稀缺红利衰减打折);官方候选时无意义。
    pub challenger_steady_vpg: f64,
    /// 账号同站普通(非官方)在管+非托管数。
    pub regular_count: usize,
    /// 普通槽容量(默认 50)。
    pub slot_cap: usize,
    /// 账号级「非官方 50 魔力槽」cutoff：victim 价值按 `value_per_gb_slotted` 算,槽外僵尸魔力归零→更易被换出。
    pub bonus_cutoff: f64,
    /// 新囤保护窗(秒)：做种时长 < 此值的**官方** victim 免于被更新官方候选换出(防刚囤就被删的 churn)。
    pub protect_recent_secs: i64,
}

#[allow(clippy::too_many_arguments)]
pub fn plan_placement(
    cands: &[EvictCand],
    c_size: u64,
    c_val: f64,
    allow_break_hnr: bool,
    w: &scoring::ScoringWeights,
    allow_buffer: bool,
    guard: &EvictGuard,
    m: &MagicModel,
) -> Option<(usize, Vec<ManagedView>)> {
    let mut best: Option<(usize, Vec<ManagedView>, f64)> = None; // (idx, victims, score)
    for cand in cands {
        let ceiling = if allow_buffer {
            cand.cap.saturating_add(cand.extra_buffer)
        } else {
            cand.cap
        };
        // 压回 cap 内需腾出的字节（始终以 cap 为删种目标，缓存容量仅兜底超出量）。
        let deficit_to_cap = cand.used.saturating_add(c_size).saturating_sub(cand.cap);
        if deficit_to_cap == 0 {
            continue; // 不超 cap 的情形已由 alloc::select 处理
        }
        // victim：可回收 + 单位收益严格低于新种，按收益升序。
        // **官方种有条件保护**:当触发回收的候选是普通种时,官方 victim 须通过苛刻判定(普通槽未满 +
        // 普通稳态魔力 > 官方×裕度)才可被删;否则官方种不进 victim 池(即便其每GB价值更低)。
        let mut vics: Vec<&ManagedView> = cand
            .views
            .iter()
            .filter(|v| {
                // 新囤官方免死：做种时长 < 保护窗的官方 victim 不被换出(防刚囤的大官方被更新官方候选秒删)。
                if v.official && v.seeding_secs < guard.protect_recent_secs {
                    return false;
                }
                let eligible = if v.official && !guard.challenger_official {
                    scoring::reclaim_eligible_guarded(
                        v,
                        allow_break_hnr,
                        guard.challenger_steady_vpg,
                        guard.regular_count,
                        guard.slot_cap,
                        m,
                    )
                } else {
                    scoring::reclaim_eligible(v, allow_break_hnr)
                };
                // 槽感知价值：槽外零魔力非官方 value 塌到仅剩上传分,更易低于新种、被换出。
                eligible && scoring::value_per_gb_slotted(v, w, guard.bonus_cutoff, m) < c_val
            })
            .collect();
        // 排序主键=槽感知每GB价值(升序,最劣先删);次键=连接集中度(大种键更高→更晚删=同等价值保大种,省连接/抗排队)。
        vics.sort_by(|a, b| {
            let ka = scoring::value_per_gb_slotted(a, w, guard.bonus_cutoff, m)
                + scoring::CONC_RECLAIM_WEIGHT * scoring::concentration_value(a);
            let kb = scoring::value_per_gb_slotted(b, w, guard.bonus_cutoff, m)
                + scoring::CONC_RECLAIM_WEIGHT * scoring::concentration_value(b);
            ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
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
        let fill = if cand.cap > 0 {
            used_after as f64 / cand.cap as f64
        } else {
            0.0
        };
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
        // 同 bindings：仅运行态已连接的下载器(allowed 本就来自已过滤的 bindings，这里再兜一层防御)。
        .filter(|(_, d)| dl_clients.iter().any(|(id, _)| id == &d.id))
        .filter(|(i, d)| {
            allowed.contains(i) && d.enabled && d.does_passive_reclaim() && d.capacity_cap.is_some()
        })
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

/// 由候选种 + 普通在管数 + 账号级槽 cutoff 构造官方保护 + 槽感知上下文。
fn evict_guard(
    c: &TorrentView,
    regular_count: usize,
    bonus_cutoff: f64,
    m: &MagicModel,
) -> EvictGuard {
    EvictGuard {
        challenger_official: c.official,
        challenger_steady_vpg: if c.official {
            0.0
        } else {
            scoring::steady_regular_vpg(c.seeders, scoring::STEADY_REGULAR_DECAY, m)
        },
        regular_count,
        slot_cap: m.regular_slot_cap,
        bonus_cutoff,
        protect_recent_secs: scoring::HOARD_PROTECT_RECENT_SECS,
    }
}

/// 被动以旧换新：删更劣旧种把 used+size 压回 cap 内，腾不够则放弃（不超额）。
#[allow(clippy::too_many_arguments)]
fn try_passive_evict(
    c: &TorrentView,
    acct: &AccountConfig,
    dl_clients: &[(String, Arc<dyn Downloader>)],
    dl_used: &[u64],
    dl_views: &[Vec<ManagedView>],
    w: &scoring::ScoringWeights,
    allowed: &HashSet<usize>,
    regular_count: usize,
    bonus_cutoff: f64,
    m: &MagicModel,
) -> Option<(usize, Vec<ManagedView>)> {
    let c_val = scoring::value_per_gb_slotted(&candidate_view(c), w, bonus_cutoff, m);
    let cands = evict_cands(acct, dl_clients, dl_used, dl_views, allowed);
    plan_placement(
        &cands,
        c.size_bytes,
        c_val,
        acct.allow_break_hnr,
        w,
        false,
        &evict_guard(c, regular_count, bonus_cutoff, m),
        m,
    )
}

/// 突发收种：删尽更劣旧种后仍超 cap 的部分借用额外缓存容量（每轮仅给最优的那一个新种）。
#[allow(clippy::too_many_arguments)]
fn try_burst_evict(
    c: &TorrentView,
    acct: &AccountConfig,
    dl_clients: &[(String, Arc<dyn Downloader>)],
    dl_used: &[u64],
    dl_views: &[Vec<ManagedView>],
    w: &scoring::ScoringWeights,
    allowed: &HashSet<usize>,
    regular_count: usize,
    bonus_cutoff: f64,
    m: &MagicModel,
) -> Option<(usize, Vec<ManagedView>)> {
    let c_val = scoring::value_per_gb_slotted(&candidate_view(c), w, bonus_cutoff, m);
    let cands = evict_cands(acct, dl_clients, dl_used, dl_views, allowed);
    plan_placement(
        &cands,
        c.size_bytes,
        c_val,
        acct.allow_break_hnr,
        w,
        true,
        &evict_guard(c, regular_count, bonus_cutoff, m),
        m,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use autopt_core::scope::ManagementScope;

    /// 测试统一用 m-team 标定。
    fn mm() -> MagicModel {
        MagicModel::mteam()
    }

    /// 中性 EvictGuard（challenger_official=true → 不触发官方保护分支，保持放置测试原语义）。
    fn ng() -> EvictGuard {
        EvictGuard {
            challenger_official: true,
            challenger_steady_vpg: 0.0,
            regular_count: 0,
            slot_cap: 50,
            bonus_cutoff: 0.0,
            protect_recent_secs: 0,
        }
    }

    fn dl(cap: Option<u64>) -> DownloaderConfig {
        DownloaderConfig {
            id: "d".into(),
            kind: "qbittorrent".into(),
            url: String::new(),
            username: String::new(),
            password: String::new(),
            capacity_cap: cap,
            save_path: None,
            category: None,
            management_scope: ManagementScope::default(),
            weight: 1.0,
            extra_buffer_bytes: 0,
            reclaim_strategy: crate::config::ReclaimStrategy::Passive,
            preference: Default::default(),
            paused_on_add: true,
            force_seed_top_n: 0,
            force_seed_upload_limit_bps: 0,
            prune_out_of_slot_regulars: true,
            file_optimize: crate::config::FileOptimize::Off,
            accepts: Default::default(),
            enabled: true,
        }
    }

    #[test]
    fn classify_kind_freewindow_routes_official_to_bonus() {
        // 限免期官方(准入两侧都过)→ 强制 Bonus(即便命中上行规则)。
        assert_eq!(classify_kind(true, true, true, true), Some(CandKind::Bonus));
        // 限免期非官方 → 仍上行优先。
        assert_eq!(
            classify_kind(true, false, true, true),
            Some(CandKind::Upload)
        );
        // 限免期官方但魔力准入不过 → 退回上行。
        assert_eq!(
            classify_kind(true, true, true, false),
            Some(CandKind::Upload)
        );
        // 非限免期官方 → 上行优先(旧行为)。
        assert_eq!(
            classify_kind(false, true, true, true),
            Some(CandKind::Upload)
        );
        // 仅魔力准入 → Bonus。
        assert_eq!(
            classify_kind(false, false, false, true),
            Some(CandKind::Bonus)
        );
        // 两侧都不过 → None。
        assert_eq!(classify_kind(true, true, false, false), None);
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
    fn next_free_deadline_empty_is_none() {
        assert_eq!(next_free_deadline(&[], 1000, 120), None);
    }

    #[test]
    fn next_free_deadline_picks_earliest() {
        let now = 1000;
        // 触发时刻 = free_until − grace；取最早的延迟。500 那个最早：(1000+500)−120−1000 = 380。
        assert_eq!(
            next_free_deadline(&[now + 1000, now + 500, now + 3000], now, 120),
            Some(380)
        );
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
        assert_eq!(
            next_free_deadline(&[now - 10, now, now + 500], now, 120),
            Some(380)
        );
        // 全部已到期 → None。
        assert_eq!(next_free_deadline(&[now - 100, now - 5], now, 120), None);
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

    #[test]
    fn need_download_pause_logic() {
        // 免费(未过期) → 永不因分享率停载（免费不计分享率），无论 paid_ok。
        assert!(!need_download_pause(false, false, 0.5, false));
        assert!(!need_download_pause(false, false, 0.5, true));
        // 免费到期未下完 → 停（保上传待核验）。
        assert!(need_download_pause(false, true, 0.5, true));
        // 非免费未下完 + 不允许付费/分享率不达标 → 停（默认场景，绝不擅自产生付费下载量）。
        assert!(need_download_pause(true, false, 0.5, false));
        // 非免费未下完 + 允许付费且分享率达标 → 不停（用户显式允许）。
        assert!(!need_download_pause(true, false, 0.5, true));
        // 已下完 → 无需停载（无论档位）。
        assert!(!need_download_pause(true, true, 1.0, false));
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
            // 过完成宽限(6h)：回收资格测试针对 HnR/保护/价值语义，不测新完成免死窗。
            seeding_secs: 100_000,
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
            age_secs: 0,
            magic_eligible: true,
            progress: 1.0,
            download_halted: false,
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
        let (idx, victims) =
            plan_placement(&cands, 10 * GB, 1e9, false, &w, false, &ng(), &mm()).expect("应可腾位");
        assert_eq!(idx, 0);
        assert_eq!(victims.len(), 2); // 两个 6GB 凑够 10GB
    }

    #[test]
    fn passive_guard_blocks_when_new_not_better() {
        let w = weights();
        let views = vec![mview("a", 6.0, 100, false)];
        let cands = vec![cand(100, 100, 0, &views)];
        // c_val = 0 → 没有「严格更劣」的旧种可换 → 不换（防抖动护栏）
        assert!(plan_placement(&cands, 10 * GB, 0.0, false, &w, false, &ng(), &mm()).is_none());
    }

    #[test]
    fn passive_none_when_cannot_free_enough() {
        let w = weights();
        let views = vec![mview("a", 3.0, 100, false)]; // 仅 3GB 可腾，不够压回 cap
        let cands = vec![cand(100, 100, 0, &views)];
        assert!(plan_placement(&cands, 10 * GB, 1e9, false, &w, false, &ng(), &mm()).is_none());
    }

    #[test]
    fn passive_skips_protected_victims() {
        let w = weights();
        let views = vec![mview("a", 20.0, 100, true)]; // 够大但受保护
        let cands = vec![cand(100, 100, 0, &views)];
        assert!(plan_placement(&cands, 10 * GB, 1e9, false, &w, false, &ng(), &mm()).is_none());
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
        assert!(plan_placement(&cands, 250 * GB, 1e9, false, &w, false, &ng(), &mm()).is_none());
        // 突发（借缓存）：950+250=1200 ≤ 1000+300 → 可收下，且无可删 victim
        let (idx, victims) = plan_placement(&cands, 250 * GB, 1e9, false, &w, true, &ng(), &mm())
            .expect("应借缓存收下");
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
        let (idx, victims) =
            plan_placement(&cands, 250 * GB, 1e9, false, &w, true, &ng(), &mm()).expect("应可收下");
        assert_eq!(idx, 0);
        assert_eq!(victims.len(), 1); // 删掉那 100G 低价值旧种
    }
}
