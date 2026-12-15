//! 下载器数据分级刷新缓存（运行态、仅内存）。
//!
//! 按「数据量/时效」分级：T1 实时(速度+正在下载的种子)高频、T2(可用空间)中频、
//! T3(全部种子列表)低频。上行速度做 EMA 平滑，供「上行饱和」判断用，避免瞬时抖动。
//! 详见 `docs/guidelines/refresh-tiers.md`（历史设计见 `docs/design-history/specs/_archive/2026-06-27-downloader-refresh-tiers.md`）。

use std::collections::{HashMap, HashSet};

use autopt_downloader::{DlTorrent, QueueSettings, SpeedInfo};
use tokio::sync::RwLock;

/// 站点数据缓存的默认账号级内存上限（估算值）。
/// TODO: 后续把该值提升为可配置项，并在 WebUI 暴露。
pub const SITE_CACHE_MAX_EST_BYTES_PER_ACCOUNT: usize = 200 * 1024 * 1024;

/// 单个下载器的分级缓存。
#[derive(Default, Clone)]
pub struct DlCache {
    /// 本账号站点的 tracker 连通性抽查（无 URL/passkey）；刷新由 scan/monitor/reclaim 共用 T3 周期。
    pub tracker_health: Option<crate::orchestrator::health::TrackerHealth>,
    pub queue: Option<QueueSettings>,
    pub queue_at: i64,
    pub queue_error: bool,
    /// 最近一次 T1 采到的全局速率/限速。
    pub speed: SpeedInfo,
    /// 平滑后的上行速率（字节/秒，EMA）。用于「上行饱和」判断（窗口 = ema_window_secs）。
    pub up_ema: f64,
    ema_inited: bool,
    /// 仪表盘展示用的多档平滑上/下行均速（字节/秒，EMA），与各 `dashboard_speed_windows_secs` 一一对应
    /// (默认三档:T1/5分钟/1小时)。与 `up_ema`(饱和判断)分开、互不影响。
    pub up_ema_disp: Vec<f64>,
    pub dl_ema_disp: Vec<f64>,
    /// T2：磁盘可用空间。
    pub free_space: Option<u64>,
    /// T1：仅"正在下载"的种子（活跃子集，轻量）。
    pub downloading: Vec<DlTorrent>,
    /// T3：全部种子列表（全字段）。
    pub full_list: Vec<DlTorrent>,
    /// 上行**连续**饱和的起始 unix 秒（0=当前未饱和）。T1 每采样维护：饱和→保持首次时刻；
    /// 回落→清零。供「上行长期饱和 → 取消极高价值破例(只换不进)」判定（边际上行≈0 时别再进货）。
    pub saturated_since: i64,
    /// 各级最后更新 unix 秒（0=从未）。
    pub t1_at: i64,
    pub t2_at: i64,
    pub t3_at: i64,
}

impl DlCache {
    /// 用一次 T1 采样更新平滑上行。`window_secs`=平滑时间窗，`dt_secs`=距上次采样间隔。
    /// EMA：`α = dt/(window+dt)`（dt 越大权重越高，避免间隔不均导致失真）。
    pub fn observe_upload(&mut self, sample: f64, window_secs: f64, dt_secs: f64) {
        if !self.ema_inited {
            self.up_ema = sample;
            self.ema_inited = true;
            return;
        }
        let w = window_secs.max(1.0);
        let dt = dt_secs.max(0.0);
        let alpha = (dt / (w + dt)).clamp(0.0, 1.0);
        self.up_ema = alpha * sample + (1.0 - alpha) * self.up_ema;
    }

    /// 用一次 T1 采样更新**展示用**多档上/下行均速 EMA（各档独立窗口，与饱和 EMA 独立）。
    /// 档数/窗口变化(配置改)时按新长度重新播种,避免错位。
    pub fn observe_display(&mut self, up: f64, dl: f64, windows: &[u64], dt_secs: f64) {
        // 首次或档数变化 → 用当前采样播种各档。
        if self.up_ema_disp.len() != windows.len() {
            self.up_ema_disp = vec![up; windows.len()];
            self.dl_ema_disp = vec![dl; windows.len()];
            return;
        }
        let dt = dt_secs.max(0.0);
        for (i, w) in windows.iter().enumerate() {
            let win = (*w as f64).max(1.0);
            let alpha = (dt / (win + dt)).clamp(0.0, 1.0);
            self.up_ema_disp[i] = alpha * up + (1.0 - alpha) * self.up_ema_disp[i];
            self.dl_ema_disp[i] = alpha * dl + (1.0 - alpha) * self.dl_ema_disp[i];
        }
    }

    /// 上行链路是否已饱和（平滑上行达限速的 `frac`）。无已知限速则视为未饱和。
    pub fn upload_saturated(&self, frac: f64) -> bool {
        match self.speed.up_limit {
            Some(lim) if lim > 0 => self.up_ema >= lim as f64 * frac,
            _ => false,
        }
    }
}

/// 站点侧某种子的实时信息（魔力计算用）。键为 `(account_id, torrent_id)`。
#[derive(Clone, Default)]
pub struct SiteInfo {
    pub seeders: u64,
    pub leechers: u64,
    pub official: bool,
    /// 种子发布时间(unix 秒,站点 createdDate)。0=未知。用于魔力时间因子(种龄)。
    pub created_at: i64,
    /// 该种最近一次扫描时的折扣档标签(`dlrate_*`)。供监控核验/改档(免费到期后重新判定 half/full)。空=未知。
    pub dlrate: String,
    /// 该 SiteInfo 的采样时刻(unix 秒)。监控据此判断缓存是否够新以采信。
    pub seen_at: i64,
}

/// 某账号/下载器下，属于该账号站点 tracker 的种子 hash 索引。
#[derive(Clone, Default)]
pub struct TrackerIndex {
    pub same_site: HashSet<String>,
}

/// 全部下载器的缓存表，键为 `(account_id, downloader_id)`；外加站点数据缓存（仅内存）。
#[derive(Default)]
pub struct CacheStore {
    map: RwLock<HashMap<(String, String), DlCache>>,
    /// 站点数据：`(account_id, torrent_id) → SiteInfo`。由扫描的搜索结果顺带填充（零额外请求）。
    site: RwLock<HashMap<(String, String), SiteInfo>>,
    /// tracker 归属索引：`(account_id, downloader_id) → 同站 tracker 的 info_hash 集合`。
    /// 由已取得的下载器全量列表顺手维护，避免每次拼装/接管都重复扫描 tracker 字符串。
    tracker: RwLock<HashMap<(String, String), TrackerIndex>>,
}

impl CacheStore {
    pub async fn get(&self, acct: &str, dl: &str) -> Option<DlCache> {
        self.map
            .read()
            .await
            .get(&(acct.to_string(), dl.to_string()))
            .cloned()
    }

    /// 读改写某下载器缓存项（不存在则新建）。
    pub async fn update(&self, acct: &str, dl: &str, f: impl FnOnce(&mut DlCache)) {
        let mut g = self.map.write().await;
        let e = g.entry((acct.to_string(), dl.to_string())).or_default();
        f(e);
    }

    /// 写入/更新某种子的站点信息（扫描搜索结果顺带填充）。
    pub async fn put_site(&self, acct: &str, tid: &str, info: SiteInfo) {
        if tid.is_empty() {
            return;
        }
        let mut g = self.site.write().await;
        g.insert((acct.to_string(), tid.to_string()), info);
        prune_site_cache_for_account(&mut g, acct, SITE_CACHE_MAX_EST_BYTES_PER_ACCOUNT);
    }

    /// 读某种子的站点信息（魔力计算用，可能为空=未缓存）。
    pub async fn get_site(&self, acct: &str, tid: &str) -> Option<SiteInfo> {
        self.site
            .read()
            .await
            .get(&(acct.to_string(), tid.to_string()))
            .cloned()
    }

    /// 用当前下载器全量列表刷新「同站 tracker」索引。调用方通常刚刚 list() 完，顺手维护即可。
    pub async fn update_tracker_index(
        &self,
        acct: &str,
        dl: &str,
        list: &[DlTorrent],
        tracker_hosts: &[&str],
    ) -> TrackerIndex {
        let same_site = same_site_hashes(list, tracker_hosts);
        let idx = TrackerIndex { same_site };
        self.tracker
            .write()
            .await
            .insert((acct.to_string(), dl.to_string()), idx.clone());
        idx
    }

    /// 读取最近维护的同站 tracker 索引。
    pub async fn tracker_index(&self, acct: &str, dl: &str) -> Option<TrackerIndex> {
        self.tracker
            .read()
            .await
            .get(&(acct.to_string(), dl.to_string()))
            .cloned()
    }
}

pub fn same_site_hashes(list: &[DlTorrent], tracker_hosts: &[&str]) -> HashSet<String> {
    list.iter()
        .filter(|t| !t.tracker.is_empty() && tracker_hosts.iter().any(|h| t.tracker.contains(h)))
        .map(|t| t.hash.clone())
        .collect()
}

fn prune_site_cache_for_account(
    g: &mut HashMap<(String, String), SiteInfo>,
    acct: &str,
    max_est_bytes: usize,
) {
    let mut entries: Vec<(String, i64, usize)> = g
        .iter()
        .filter(|((a, _), _)| a == acct)
        .map(|((_, tid), info)| {
            (
                tid.clone(),
                info.seen_at,
                estimate_site_entry_bytes(acct, tid, info),
            )
        })
        .collect();
    let mut total: usize = entries.iter().map(|(_, _, n)| *n).sum();
    if total <= max_est_bytes {
        return;
    }
    entries.sort_by_key(|(_, seen_at, _)| *seen_at);
    for (tid, _, n) in entries {
        if total <= max_est_bytes {
            break;
        }
        if g.remove(&(acct.to_string(), tid)).is_some() {
            total = total.saturating_sub(n);
        }
    }
}

fn estimate_site_entry_bytes(acct: &str, tid: &str, info: &SiteInfo) -> usize {
    // 粗略估算 HashMap entry + key String + SiteInfo/String 容量。用于容量上限，不追求精确到字节。
    160 + acct.len() + tid.len() + info.dlrate.capacity()
}

/// 启动后台账号 profile 刷新（cron 驱动，默认每 5 分钟）：更新 `account_profile` 缓存，
/// 供仪表盘直接读（不再每次请求实时调站点 profile）。启动后先立即取一次，保证仪表盘早有数据。
/// （G1：定时任务一律 cron。打站点 API，勿设过频。）
pub fn spawn_profiles(state: crate::state::AppState) {
    use std::sync::Arc;
    tokio::spawn(async move {
        loop {
            let targets: Vec<(String, Arc<dyn autopt_site::SiteAdapter>)> = {
                let accts = state.accounts.read().await;
                accts
                    .iter()
                    .map(|a| (a.id.clone(), a.site.clone()))
                    .collect()
            };
            for (id, site) in targets {
                if let Ok(Some(p)) = site.profile().await {
                    state.account_profile.write().await.insert(id, (p, crate::util::now_secs()));
                }
            }
            let cron = state
                .config
                .read()
                .await
                .global
                .refresh
                .clamped()
                .profile_cron;
            tokio::time::sleep(crate::cronutil::sleep_dur(
                &cron,
                crate::util::now_secs(),
                300,
            ))
            .await;
        }
    });
}

/// 启动后台分级轮询：按 T1/T2/T3 频率更新每个下载器的缓存，并维护上行 EMA。
pub fn spawn(state: crate::state::AppState) {
    use autopt_downloader::Downloader;
    use std::sync::Arc;
    use std::time::Duration;

    tokio::spawn(async move {
        loop {
            let refresh = state.config.read().await.global.refresh.clamped();
            let now = crate::util::now_secs();
            // 快照运行态（避免长时间持锁）。
            let targets: Vec<(String, String, Arc<dyn Downloader>, &'static [&'static str])> = {
                let accounts = state.accounts.read().await;
                let mut v = Vec::new();
                for a in accounts.iter() {
                    let tracker_hosts = a.site.tracker_hosts();
                    for d in &a.downloaders {
                        v.push((a.id.clone(), d.id.clone(), d.client.clone(), tracker_hosts));
                    }
                }
                v
            };
            for (acct, dl, client, tracker_hosts) in &targets {
                let cache = state.dl_cache.get(acct, dl).await.unwrap_or_default();
                // T1：速度(EMA) + 正在下载的种子。
                if now - cache.t1_at >= refresh.t1_secs as i64 {
                    let dt = if cache.t1_at == 0 {
                        refresh.t1_secs as f64
                    } else {
                        (now - cache.t1_at) as f64
                    };
                    let speed = client.speed_info().await.ok().flatten();
                    let downloading = client.list_downloading().await.ok();
                    let win = refresh.ema_window_secs as f64;
                    let disp_wins = refresh.dashboard_speed_windows_secs.clone();
                    let sat_frac = refresh.upload_saturation_pct as f64 / 100.0;
                    state
                        .dl_cache
                        .update(acct, dl, |c| {
                            if let Some(s) = speed {
                                c.observe_upload(s.up_speed as f64, win, dt);
                                c.observe_display(
                                    s.up_speed as f64,
                                    s.dl_speed as f64,
                                    &disp_wins,
                                    dt,
                                );
                                c.speed = s;
                                // 维护「连续饱和起点」：饱和保持首次时刻，回落清零（EMA 本身抗瞬时抖动）。
                                if c.upload_saturated(sat_frac) {
                                    if c.saturated_since == 0 {
                                        c.saturated_since = now;
                                    }
                                } else {
                                    c.saturated_since = 0;
                                }
                            }
                            if let Some(d) = downloading {
                                c.downloading = d;
                            }
                            c.t1_at = now;
                        })
                        .await;
                }
                // T2：磁盘可用空间。
                if now - cache.t2_at >= refresh.t2_secs as i64 {
                    let free = client.free_space(None).await.ok().flatten();
                    state
                        .dl_cache
                        .update(acct, dl, |c| {
                            c.free_space = free;
                            c.t2_at = now;
                        })
                        .await;
                }
                // T3：全部种子列表。
                if now - cache.t3_at >= refresh.t3_secs as i64 {
                    let queue = client.queue_settings().await;
                    state.dl_cache.update(acct, dl, |c| {
                        c.queue_error = queue.is_err();
                        if let Ok(q) = queue {
                            c.queue = q;
                            c.queue_at = now;
                        }
                    }).await;
                    if let Ok(list) = client.list().await {
                        state
                            .dl_cache
                            .update_tracker_index(acct, dl, &list, tracker_hosts)
                            .await;
                        state
                            .dl_cache
                            .update(acct, dl, |c| {
                                c.full_list = list;
                                c.t3_at = now;
                            })
                            .await;
                    }
                }
            }
            // 轮询节拍：取 T1 周期但夹在 [2,10]s，避免空转或太迟。
            let tick = refresh.t1_secs.clamp(2, 10);
            tokio::time::sleep(Duration::from_secs(tick)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ema_first_sample_seeds_value() {
        let mut c = DlCache::default();
        c.observe_upload(1000.0, 60.0, 10.0);
        assert_eq!(c.up_ema, 1000.0); // 首采直接取值
    }

    #[test]
    fn ema_smooths_towards_samples() {
        let mut c = DlCache::default();
        c.observe_upload(0.0, 60.0, 10.0); // 初值 0
        c.observe_upload(1200.0, 60.0, 10.0); // α=10/70≈0.143
        assert!(c.up_ema > 100.0 && c.up_ema < 300.0, "ema={}", c.up_ema);
        // 持续高采样 → 逐步逼近
        for _ in 0..20 {
            c.observe_upload(1200.0, 60.0, 10.0);
        }
        assert!(c.up_ema > 1000.0, "ema={}", c.up_ema);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)] // ema_inited 私有，无法在初始化器里设
    fn saturation_uses_ema_and_limit() {
        let mut c = DlCache::default();
        c.speed = SpeedInfo {
            up_limit: Some(1000),
            ..Default::default()
        };
        c.up_ema = 950.0;
        assert!(c.upload_saturated(0.9)); // 950 ≥ 900
        c.up_ema = 800.0;
        assert!(!c.upload_saturated(0.9)); // 800 < 900
        c.speed.up_limit = None;
        c.up_ema = 1e9;
        assert!(!c.upload_saturated(0.9)); // 无限速 → 不饱和
    }
}
