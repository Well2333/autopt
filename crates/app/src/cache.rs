//! 下载器数据分级刷新缓存（运行态、仅内存）。
//!
//! 按「数据量/时效」分级：T1 实时(速度+正在下载的种子)高频、T2(可用空间)中频、
//! T3(全部种子列表)低频。上行速度做 EMA 平滑，供「上行饱和」判断用，避免瞬时抖动。
//! 详见 `docs/superpowers/specs/2026-06-27-downloader-refresh-tiers.md`。

use std::collections::HashMap;

use autopt_downloader::{DlTorrent, SpeedInfo};
use tokio::sync::RwLock;

/// 单个下载器的分级缓存。
#[derive(Default, Clone)]
pub struct DlCache {
    /// 最近一次 T1 采到的全局速率/限速。
    pub speed: SpeedInfo,
    /// 平滑后的上行速率（字节/秒，EMA）。
    pub up_ema: f64,
    ema_inited: bool,
    /// T2：磁盘可用空间。
    pub free_space: Option<u64>,
    /// T1：仅"正在下载"的种子（活跃子集，轻量）。
    pub downloading: Vec<DlTorrent>,
    /// T3：全部种子列表（全字段）。
    pub full_list: Vec<DlTorrent>,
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
}

/// 全部下载器的缓存表，键为 `(account_id, downloader_id)`；外加站点数据缓存（仅内存）。
#[derive(Default)]
pub struct CacheStore {
    map: RwLock<HashMap<(String, String), DlCache>>,
    /// 站点数据：`(account_id, torrent_id) → SiteInfo`。由扫描的搜索结果顺带填充（零额外请求）。
    site: RwLock<HashMap<(String, String), SiteInfo>>,
}

impl CacheStore {
    pub async fn get(&self, acct: &str, dl: &str) -> Option<DlCache> {
        self.map.read().await.get(&(acct.to_string(), dl.to_string())).cloned()
    }

    /// 读改写某下载器缓存项（不存在则新建）。
    pub async fn update(&self, acct: &str, dl: &str, f: impl FnOnce(&mut DlCache)) {
        let mut g = self.map.write().await;
        let e = g.entry((acct.to_string(), dl.to_string())).or_default();
        f(e);
    }

    /// 失效某下载器的 T3（加/删种后调用，使下次轮询立即重取全量）。
    #[allow(dead_code)] // 后续阶段：各消费方改读缓存时在写操作后调用
    pub async fn invalidate_full_list(&self, acct: &str, dl: &str) {
        let mut g = self.map.write().await;
        if let Some(e) = g.get_mut(&(acct.to_string(), dl.to_string())) {
            e.t3_at = 0;
        }
    }

    /// 写入/更新某种子的站点信息（扫描搜索结果顺带填充）。
    pub async fn put_site(&self, acct: &str, tid: &str, info: SiteInfo) {
        if tid.is_empty() {
            return;
        }
        self.site.write().await.insert((acct.to_string(), tid.to_string()), info);
    }

    /// 读某种子的站点信息（魔力计算用，可能为空=未缓存）。
    pub async fn get_site(&self, acct: &str, tid: &str) -> Option<SiteInfo> {
        self.site.read().await.get(&(acct.to_string(), tid.to_string())).cloned()
    }
}

/// 启动后台分级轮询：按 T1/T2/T3 频率更新每个下载器的缓存，并维护上行 EMA。
pub fn spawn(state: crate::state::AppState) {
    use std::sync::Arc;
    use std::time::Duration;
    use autopt_downloader::Downloader;

    tokio::spawn(async move {
        loop {
            let refresh = state.config.read().await.global.refresh.clamped();
            let now = crate::util::now_secs();
            // 快照运行态（避免长时间持锁）。
            let targets: Vec<(String, String, Arc<dyn Downloader>)> = {
                let accounts = state.accounts.read().await;
                let mut v = Vec::new();
                for a in accounts.iter() {
                    for d in &a.downloaders {
                        v.push((a.id.clone(), d.id.clone(), d.client.clone()));
                    }
                }
                v
            };
            for (acct, dl, client) in &targets {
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
                    state
                        .dl_cache
                        .update(acct, dl, |c| {
                            if let Some(s) = speed {
                                c.observe_upload(s.up_speed as f64, win, dt);
                                c.speed = s;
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
                    if let Ok(list) = client.list().await {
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
        c.speed = SpeedInfo { up_limit: Some(1000), ..Default::default() };
        c.up_ema = 950.0;
        assert!(c.upload_saturated(0.9)); // 950 ≥ 900
        c.up_ema = 800.0;
        assert!(!c.upload_saturated(0.9)); // 800 < 900
        c.speed.up_limit = None;
        c.up_ema = 1e9;
        assert!(!c.upload_saturated(0.9)); // 无限速 → 不饱和
    }
}
