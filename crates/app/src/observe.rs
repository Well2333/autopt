//! 长期观测采样（本地积累，绝不外发）。
//!
//! 周期性把每个托管种的「特征（体积/群体/free/官方）+ 实测上传字节产出（累计上传/做种时长）」
//! 快照写入本地 SQLite，供日后离线回归「哪些特征预测真实上传需求」与（可选）云端调参。
//! 不含任何隐私字段：无站点用户名/IP/凭据/种子名，只有数值/类别特征。
//!
//! 账号级魔力快照已移除（其时间线性/淘汰稳健假设已验证，见 docs/guidelines/observation.md）——
//! 本采样**完全不调用站点网络接口**：优先用扫描顺带填充的内存缓存，未命中时回退下载器 tracker 人数与
//! 站点名称规则。实测产出取自下载器，且用来源标记区分两种口径。

use autopt_core::model::tags;

use crate::state::AppState;

/// 采样目标快照：(账号 id, 站点适配器, [(下载器 id, 客户端)])。
/// 站点适配器仅用于纯本地 `official_from_name`，不会发网络请求。
type SampleTarget = (
    String,
    std::sync::Arc<dyn autopt_site::SiteAdapter>,
    Vec<(String, std::sync::Arc<dyn autopt_downloader::Downloader>)>,
);

/// 解析采样特征：站点缓存命中时使用权威值；缺失时回退下载器 tracker 人数与名称官方规则。
fn resolve_site_features(
    torrent: &autopt_downloader::DlTorrent,
    site_info: Option<crate::cache::SiteInfo>,
    official_from_name: bool,
) -> (u64, u64, bool, bool) {
    match site_info {
        Some(si) => (si.seeders, si.leechers, si.official, true),
        None => (torrent.seeders, torrent.leechers, official_from_name, false),
    }
}

/// 采样计划的回退间隔（秒；cron 非法时用）。低频即可——长期趋势数据，非实时监控。
const SAMPLE_FALLBACK_SECS: u64 = 3600;

/// 启动后台采样循环（cron 驱动，默认每小时）。（G1：定时任务一律 cron。）
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        loop {
            let cron = state
                .config
                .read()
                .await
                .global
                .observation
                .sample_cron
                .clone();
            tokio::time::sleep(crate::cronutil::sleep_dur(
                &cron,
                crate::util::now_secs(),
                SAMPLE_FALLBACK_SECS,
            ))
            .await;
            sample_once(&state).await;
        }
    });
}

/// 采一轮：遍历账号与其下载器，写入观测样本。出错只记日志、不中断循环。
async fn sample_once(state: &AppState) {
    // 观测为实验性可选功能：未开启则整轮跳过（不连库、不打扰下载器）。
    let obs = state.obs.read().await.clone();
    if !obs.enabled() {
        return;
    }
    let now = crate::util::now_secs();
    // 快照运行态，避免长时间持锁（克隆出 Arc 句柄后再做 IO）。
    let accounts: Vec<SampleTarget> = {
        let accts = state.accounts.read().await;
        accts
            .iter()
            .map(|a| {
                (
                    a.id.clone(),
                    a.site.clone(),
                    a.downloaders
                        .iter()
                        .map(|d| (d.id.clone(), d.client.clone()))
                        .collect(),
                )
            })
            .collect()
    };

    let mut t_rows = 0usize;
    for (aid, site, dls) in &accounts {
        let profile = state.account_profile.read().await.get(aid).cloned();
        if let Some((p, ts)) = profile {
            if let Err(e) = obs.record_account(aid, ts, p.uploaded, p.downloaded).await {
                state.log("warn", format!("站点流量快照写入失败 {e}"));
            }
        }
        for (dl_id, client) in dls {
            let list = match client.list().await {
                Ok(l) => l,
                Err(_) => continue,
            };
            let same = crate::cache::same_site_hashes(&list, site.tracker_hosts());
            for t in &list {
                if !same.contains(&t.hash) || !t.tags.iter().any(|x| x == tags::ROOT) {
                    continue;
                }
                let tid = match tags::resolve_tid(&t.comment, &t.tags) {
                    Some(id) => id,
                    None => continue,
                };
                // 群体数据优先取扫描缓存；未命中时回退下载器 tracker 值，官方身份用名称规则兜底。
                let (seeders, leechers, official, site_data_known) = resolve_site_features(
                    t,
                    state.dl_cache.get_site(aid, &tid).await,
                    site.official_from_name(&t.name),
                );
                let rate = tags::parse_dlrate(&t.tags);
                let free_remaining = match rate {
                    Some("dlrate_free" | "dlrate_2xfree") => autopt_core::FREE_UNLIMITED_SECS,
                    Some(r) => tags::dlrate_expiry(r)
                        .unwrap_or_default()
                        .saturating_sub(now)
                        .max(0),
                    None => tags::parse_free_until(&t.tags)
                        .unwrap_or_default()
                        .saturating_sub(now)
                        .max(0),
                };
                let discount = if free_remaining > 0 { "free" } else { "normal" };
                if let Err(e) = obs
                    .insert_obs_torrent(
                        now,
                        aid,
                        &tid,
                        t.size,
                        seeders,
                        leechers,
                        discount,
                        free_remaining,
                        official,
                        site_data_known,
                        t.uploaded,
                        t.seeding_time,
                        dl_id,
                        t.added_on,
                        t.downloaded,
                        t.tags.iter().any(|x| x == tags::UPLOAD),
                    )
                    .await
                {
                    state.log("warn", format!("观测样本写入失败: {e}"));
                } else {
                    t_rows += 1;
                }
            }
        }
    }
    if t_rows > 0 {
        state.log(
            "info",
            format!("观测采样：记录 {t_rows} 条种子样本（本地积累，用于后续优化）"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_site_features_are_authoritative() {
        let torrent = autopt_downloader::DlTorrent {
            seeders: 3,
            leechers: 4,
            ..Default::default()
        };
        let cached = crate::cache::SiteInfo {
            seeders: 10,
            leechers: 20,
            official: true,
            ..Default::default()
        };
        assert_eq!(
            resolve_site_features(&torrent, Some(cached), false),
            (10, 20, true, true)
        );
    }

    #[test]
    fn cache_miss_falls_back_without_turning_values_into_zero() {
        let torrent = autopt_downloader::DlTorrent {
            name: "Example-MWeb".into(),
            seeders: 3,
            leechers: 4,
            ..Default::default()
        };
        assert_eq!(
            resolve_site_features(&torrent, None, true),
            (3, 4, true, false)
        );
    }
}
