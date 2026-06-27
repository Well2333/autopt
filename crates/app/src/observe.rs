//! 长期观测采样（本地积累，绝不外发）。
//!
//! 周期性把每个托管种的「群体（做种/下载人数）+ 实测产出（累计上传/做种时长/当前上行）」
//! 和账号级「上传/下载/魔力」快照写入本地 SQLite，供日后离线数据分析与（可选）云端调参。
//! 不含任何隐私字段：无站点用户名/IP/凭据/种子名，只有数值/类别特征。
//!
//! 不额外调用站点搜索接口：群体数据取自扫描时顺带填充的内存缓存（可能为空=该种近期未出现在搜索结果里），
//! 实测产出取自下载器（无需站点请求）。账号魔力快照每轮调一次 profile（低频，约每小时）。

use std::time::Duration;

use autopt_core::model::tags;

use crate::state::AppState;

/// 采样目标快照：(账号 id, 站点适配器, [(下载器 id, 客户端)])。
type SampleTarget = (
    String,
    std::sync::Arc<dyn autopt_site::SiteAdapter>,
    Vec<(String, std::sync::Arc<dyn autopt_downloader::Downloader>)>,
);

/// 采样间隔（秒）。低频即可——这是长期趋势数据，不是实时监控。
const SAMPLE_INTERVAL_SECS: u64 = 3600;

/// 启动后台采样循环。
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(SAMPLE_INTERVAL_SECS)).await;
            sample_once(&state).await;
        }
    });
}

/// 采一轮：遍历账号与其下载器，写入观测样本。出错只记日志、不中断循环。
async fn sample_once(state: &AppState) {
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
                    a.downloaders.iter().map(|d| (d.id.clone(), d.client.clone())).collect(),
                )
            })
            .collect()
    };

    let mut t_rows = 0usize;
    for (aid, site, dls) in &accounts {
        let mut managed = 0i64;
        for (_dl_id, client) in dls {
            let list = match client.list().await {
                Ok(l) => l,
                Err(_) => continue,
            };
            for t in &list {
                if !t.tags.iter().any(|x| x == tags::ROOT) {
                    continue;
                }
                managed += 1;
                let tid = match tags::parse_tid(&t.tags) {
                    Some(id) => id,
                    None => continue,
                };
                // 群体数据：取扫描顺带缓存（可能没有→记 0，分析时可过滤）。
                let si = state.dl_cache.get_site(aid, &tid).await.unwrap_or_default();
                // 折扣/ free 剩余：从 free_until 标签粗略推断。
                let free_until = tags::parse_free_until(&t.tags).unwrap_or(0);
                let free_remaining = (free_until - now).max(0);
                let discount = if free_remaining > 0 { "free" } else { "normal" };
                if let Err(e) = state
                    .store
                    .insert_obs_torrent(
                        now, aid, &tid, t.size, si.seeders, si.leechers, discount, free_remaining,
                        si.official, t.uploaded, t.seeding_time, t.upspeed,
                    )
                    .await
                {
                    state.log("warn", format!("观测样本写入失败: {e}"));
                } else {
                    t_rows += 1;
                }
            }
        }
        // 账号级快照（魔力/上传/下载），用于反推魔力相关变量。
        if let Ok(Some(p)) = site.profile().await {
            let _ = state
                .store
                .insert_obs_account(now, aid, p.uploaded, p.downloaded, p.bonus, managed)
                .await;
        }
    }
    if t_rows > 0 {
        state.log("info", format!("观测采样：记录 {t_rows} 条种子样本（本地积累，用于后续优化）"));
    }
    // 即时上报：本轮样本写完立刻尝试上报（仅 opt-in 开启时）；失败则顺延到下轮一起发。
    crate::telemetry::upload_pending(state).await;
}
