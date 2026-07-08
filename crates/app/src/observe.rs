//! 长期观测采样（本地积累，绝不外发）。
//!
//! 周期性把每个托管种的「特征（体积/群体/free/官方）+ 实测上传字节产出（累计上传/做种时长）」
//! 快照写入本地 SQLite，供日后离线回归「哪些特征预测真实上传需求」与（可选）云端调参。
//! 不含任何隐私字段：无站点用户名/IP/凭据/种子名，只有数值/类别特征。
//!
//! 账号级魔力快照已移除（其时间线性/淘汰稳健假设已验证，见 docs/guidelines/observation.md）——
//! 因此本采样**完全不调用站点接口**：群体数据取自扫描顺带填充的内存缓存（可能为空=该种近期未出现在搜索结果里），
//! 实测产出取自下载器。零额外站点请求。

use autopt_core::model::tags;

use crate::state::AppState;

/// 采样目标快照：(账号 id, [(下载器 id, 客户端)])。不再需要站点适配器（已无账号级 profile 调用）。
type SampleTarget = (String, Vec<(String, std::sync::Arc<dyn autopt_downloader::Downloader>)>);

/// 采样计划的回退间隔（秒；cron 非法时用）。低频即可——长期趋势数据，非实时监控。
const SAMPLE_FALLBACK_SECS: u64 = 3600;

/// 启动后台采样循环（cron 驱动，默认每小时）。（G1：定时任务一律 cron。）
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        loop {
            let cron = state.config.read().await.global.observation.sample_cron.clone();
            tokio::time::sleep(crate::cronutil::sleep_dur(&cron, crate::util::now_secs(), SAMPLE_FALLBACK_SECS)).await;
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
                    a.downloaders.iter().map(|d| (d.id.clone(), d.client.clone())).collect(),
                )
            })
            .collect()
    };

    let mut t_rows = 0usize;
    for (aid, dls) in &accounts {
        for (_dl_id, client) in dls {
            let list = match client.list().await {
                Ok(l) => l,
                Err(_) => continue,
            };
            for t in &list {
                if !t.tags.iter().any(|x| x == tags::ROOT) {
                    continue;
                }
                let tid = match tags::resolve_tid(&t.comment, &t.tags) {
                    Some(id) => id,
                    None => continue,
                };
                // 群体数据：取扫描顺带缓存（可能没有→记 0，分析时可过滤）。
                let si = state.dl_cache.get_site(aid, &tid).await.unwrap_or_default();
                // 折扣/ free 剩余：从 free_until 标签粗略推断。
                let free_until = tags::parse_free_until(&t.tags).unwrap_or(0);
                let free_remaining = (free_until - now).max(0);
                let discount = if free_remaining > 0 { "free" } else { "normal" };
                if let Err(e) = obs
                    .insert_obs_torrent(
                        now, aid, &tid, t.size, si.seeders, si.leechers, discount, free_remaining,
                        si.official, t.uploaded, t.seeding_time,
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
        state.log("info", format!("观测采样：记录 {t_rows} 条种子样本（本地积累，用于后续优化）"));
    }
}
