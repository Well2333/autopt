//! 匿名遥测（opt-in，默认关）—— 双区(EU/US)择优。
//!
//! 本阶段仅实现「可达性自检 + 区域择优」：探测两个 PostHog Cloud 公共接入域名的可达性与延迟，
//! 客户端据此择优。**不发送任何遥测数据**，只对公共端点做 HTTP 探测（类似 ping）。
//! 实际事件上报 `/batch/` 与参数拉取 `/flags/` 待两个 PostHog 项目建好、拿到写入 key 后接入。
//! 设计见 `docs/superpowers/specs/2026-06-28-adaptive-templates-and-roi.md`。

use std::time::Duration;

use serde::Serialize;
use serde_json::json;

use crate::state::AppState;

/// 两个区的公共接入域名（择优用）。
pub const REGIONS: &[(&str, &str)] =
    &[("eu", "https://eu.i.posthog.com"), ("us", "https://us.i.posthog.com")];

/// 遥测上报间隔（秒）。把一轮 n 条种子聚合成**1 个 event**（数组属性），故 12h 一次很省额度。
const UPLOAD_INTERVAL_SECS: u64 = 12 * 3600;
/// 单个聚合 event 最多带多少条种子（防 event 过大；超出留待下次顺延）。
const UPLOAD_BATCH_LIMIT: i64 = 2000;
/// kv 键：已成功上报到的样本水位（ts）；上次成功上报时间（unix 秒）。
const KV_WATERMARK: &str = "telemetry_watermark";
const KV_LAST_OK: &str = "telemetry_last_ok";
/// 拉取云端参数的有效期：最近一次成功上报须在此窗口内（防「掐访问白嫖参数」）。
pub const PULL_VALID_WINDOW_SECS: i64 = 3 * 86_400;

/// 取某区的 PostHog 项目写入 key。**绝不硬编码在源码**：优先运行时环境变量，
/// 否则取构建时注入的 `option_env!`（构建发布二进制时传入）。拿不到=该区不可上报。
fn region_key(region: &str) -> Option<String> {
    let (run, build) = match region {
        "us" => ("AUTOPT_POSTHOG_US_KEY", option_env!("AUTOPT_POSTHOG_US_KEY")),
        "eu" => ("AUTOPT_POSTHOG_EU_KEY", option_env!("AUTOPT_POSTHOG_EU_KEY")),
        _ => return None,
    };
    std::env::var(run)
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| build.filter(|s| !s.is_empty()).map(|s| s.to_string()))
}

/// 某区的 (接入域名, 写入 key)。key 未配置则 None。
fn region_endpoint(region: &str) -> Option<(&'static str, String)> {
    let base = REGIONS.iter().find(|(r, _)| *r == region).map(|(_, b)| *b)?;
    Some((base, region_key(region)?))
}

/// 单个区的探测结果。
#[derive(Debug, Clone, Serialize)]
pub struct RegionProbe {
    pub region: String,
    pub host: String,
    /// 是否拿到 HTTP 响应（TCP/TLS 通即视为可达，鉴权与否无关）。
    pub ok: bool,
    /// HTTP 状态码（0=无响应/超时）。
    pub code: u16,
    pub latency_ms: u64,
}

/// 探测两个区的可达性与延迟（走传入代理）。仅 HTTP GET 公共端点，不外发任何用户数据。
pub async fn probe(proxy: Option<&str>) -> Vec<RegionProbe> {
    let mut out = Vec::with_capacity(REGIONS.len());
    for (region, base) in REGIONS {
        let mut b = reqwest::Client::builder().timeout(Duration::from_secs(12));
        if let Some(p) = proxy.filter(|s| !s.is_empty()) {
            if let Ok(px) = reqwest::Proxy::all(p) {
                b = b.proxy(px);
            }
        }
        let client = match b.build() {
            Ok(c) => c,
            Err(_) => {
                out.push(RegionProbe {
                    region: region.to_string(),
                    host: base.to_string(),
                    ok: false,
                    code: 0,
                    latency_ms: 0,
                });
                continue;
            }
        };
        let start = std::time::Instant::now();
        let (ok, code) = match client.get(format!("{base}/")).send().await {
            Ok(r) => (true, r.status().as_u16()),
            Err(_) => (false, 0),
        };
        out.push(RegionProbe {
            region: region.to_string(),
            host: base.to_string(),
            ok,
            code,
            latency_ms: start.elapsed().as_millis() as u64,
        });
    }
    out
}

/// 从探测结果择优：可达且延迟最低者。全不可达则 None。
pub fn pick_best(probes: &[RegionProbe]) -> Option<String> {
    probes
        .iter()
        .filter(|p| p.ok)
        .min_by_key(|p| p.latency_ms)
        .map(|p| p.region.clone())
}

/// 按配置解析要用的区与其 (域名, key)。region="auto" 时探测择优；固定 eu/us 直接用。
/// 该区无 key（未注入环境变量）则回退另一区；都没有则 None。
async fn resolve_region(region_pref: &str, proxy: Option<&str>) -> Option<(&'static str, String)> {
    let order: Vec<&str> = match region_pref {
        "eu" => vec!["eu", "us"],
        "us" => vec!["us", "eu"],
        _ => {
            // auto：按可达性择优，挑中的排前面，另一区兜底。
            let probes = probe(proxy).await;
            match pick_best(&probes) {
                Some(r) if r == "eu" => vec!["eu", "us"],
                Some(_) => vec!["us", "eu"],
                None => vec!["us", "eu"],
            }
        }
    };
    order.into_iter().find_map(region_endpoint)
}

/// 非可逆伪匿名哈希（每安装加盐）：把 account/tid 这类标识符变成稳定但不可还原的短串，
/// 既能在分析时按同一标识分组、又不暴露原值。非加密用途。
fn anon_hash(salt: &str, v: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    salt.hash(&mut h);
    v.hash(&mut h);
    format!("{:016x}", h.finish())
}

/// 把一轮观测样本**聚合成 1 个 event**（数组属性）POST 到 PostHog `/capture/`。
/// 仅匿名特征，无隐私字段；同时用 `$set` 写 person 属性 `last_upload`，供服务端用「最近是否上报」
/// 作为下发参数的门槛（防掐访问白嫖）。返回是否成功。
async fn capture_aggregate(
    base: &str,
    key: &str,
    distinct_id: &str,
    rows: &[crate::config::ObsTorrentRow],
    proxy: Option<&str>,
) -> bool {
    if rows.is_empty() {
        return true;
    }
    let app_ver = env!("CARGO_PKG_VERSION");
    let now_iso = chrono::DateTime::from_timestamp(crate::util::now_secs(), 0).map(|d| d.to_rfc3339());
    let items: Vec<serde_json::Value> = rows
        .iter()
        .map(|r| {
            let up_rate = if r.seeding_secs > 0 { r.uploaded as f64 / r.seeding_secs as f64 } else { 0.0 };
            json!({
                "ts": r.ts,
                "acct_h": anon_hash(distinct_id, &r.account),
                "tid_h": anon_hash(distinct_id, &r.tid),
                "size_gb": r.size_bytes as f64 / 1_073_741_824.0,
                "seeders": r.seeders,
                "leechers": r.leechers,
                "discount": r.discount,
                "free_remaining_secs": r.free_remaining,
                "official": r.official,
                "uploaded": r.uploaded,
                "seeding_secs": r.seeding_secs,
                "upspeed": r.upspeed,
                "up_rate_bps": up_rate,
            })
        })
        .collect();
    let body = json!({
        "api_key": key,
        "event": "obs_batch",
        "distinct_id": distinct_id,
        "timestamp": now_iso,
        "properties": {
            "count": items.len(),
            "items": items,
            "app_ver": app_ver,
            "$lib": "autopt",
            // person 属性：最近上报时间——服务端据此（最近 3 天内）放行参数下发。
            "$set": { "last_upload": now_iso }
        }
    });
    let mut b = reqwest::Client::builder().timeout(Duration::from_secs(30));
    if let Some(p) = proxy.filter(|s| !s.is_empty()) {
        if let Ok(px) = reqwest::Proxy::all(p) {
            b = b.proxy(px);
        }
    }
    let client = match b.build() {
        Ok(c) => c,
        Err(_) => return false,
    };
    match client.post(format!("{base}/capture/")).json(&body).send().await {
        Ok(r) => r.status().is_success(),
        Err(_) => false,
    }
}

/// 最近一次成功上报的 unix 秒（0=从未）。
pub async fn last_upload_ts(state: &AppState) -> i64 {
    state.store.get_kv(KV_LAST_OK).await.and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// 是否允许拉取云端参数：取决于「最近一次成功上报是否在有效窗口内」，而非功能开关
/// （防有人掐断上报访问却照拉参数白嫖）。
pub async fn can_pull(state: &AppState) -> bool {
    let last_ok = last_upload_ts(state).await;
    last_ok > 0 && crate::util::now_secs() - last_ok <= PULL_VALID_WINDOW_SECS
}

/// 启动遥测上报循环：每 6h 一次；仅在 opt-in 开启时上报，且严格走配置的代理。
pub fn spawn_uploader(state: AppState) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(UPLOAD_INTERVAL_SECS)).await;
            upload_once(&state).await;
        }
    });
}

/// 立即发送一条合成测试事件到当前应选区，用于验证 key/网络是否打通。返回所用接入域名。
pub async fn send_test(state: &AppState) -> Result<String, String> {
    let (region_pref, proxy) = {
        let cfg = state.config.read().await;
        (
            cfg.global.telemetry.region.clone(),
            cfg.global.network.proxy_for("telemetry").map(|s| s.to_string()),
        )
    };
    let (base, key) = resolve_region(&region_pref, proxy.as_deref())
        .await
        .ok_or_else(|| "未注入 PostHog 写入 key（构建时 AUTOPT_POSTHOG_*_KEY）".to_string())?;
    let anon_id = state.store.get_or_create_anon_id().await;
    let now = crate::util::now_secs();
    let row = crate::config::ObsTorrentRow {
        ts: now,
        account: "test".into(),
        tid: "test".into(),
        size_bytes: 21_474_836_480,
        seeders: 3,
        leechers: 40,
        discount: "free".into(),
        free_remaining: 9000,
        official: false,
        uploaded: 1_234_567,
        seeding_secs: 3600,
        upspeed: 800_000,
    };
    if capture_aggregate(base, &key, &anon_id, &[row], proxy.as_deref()).await {
        // 测试也算一次有效上报，刷新「最近上报时间」。
        state.store.set_kv(KV_LAST_OK, &crate::util::now_secs().to_string()).await;
        Ok(base.to_string())
    } else {
        Err("上报失败（网络/代理/key？）".into())
    }
}

async fn upload_once(state: &AppState) {
    let (enabled, region_pref, proxy) = {
        let cfg = state.config.read().await;
        (
            cfg.global.telemetry.enabled,
            cfg.global.telemetry.region.clone(),
            cfg.global.network.proxy_for("telemetry").map(|s| s.to_string()),
        )
    };
    if !enabled {
        return; // 未 opt-in：绝不外发
    }
    // 本地 DB 当作上报队列：从「已成功上报水位」之后取新样本；上报成功才推进水位，
    // 失败则水位不动 → 这批连同新产生的样本顺延到下次（含断网情况）。
    let watermark: i64 = state.store.get_kv(KV_WATERMARK).await.and_then(|s| s.parse().ok()).unwrap_or(0);
    let rows = state.store.obs_torrent_since(watermark, UPLOAD_BATCH_LIMIT).await;
    if rows.is_empty() {
        return;
    }
    let (base, key) = match resolve_region(&region_pref, proxy.as_deref()).await {
        Some(x) => x,
        None => {
            state.log("warn", "遥测已开启但未注入 PostHog 写入 key（AUTOPT_POSTHOG_*_KEY），跳过上报（样本顺延）");
            return;
        }
    };
    let anon_id = state.store.get_or_create_anon_id().await;
    let n = rows.len();
    let max_ts = rows.iter().map(|r| r.ts).max().unwrap_or(watermark);
    if capture_aggregate(base, &key, &anon_id, &rows, proxy.as_deref()).await {
        let now = crate::util::now_secs();
        state.store.set_kv(KV_WATERMARK, &max_ts.to_string()).await; // 推进水位
        state.store.set_kv(KV_LAST_OK, &now.to_string()).await; // 刷新有效期
        state.log("info", format!("匿名遥测：已上报 {n} 条样本（聚合 1 event，{base}）"));
    } else {
        // 不推进水位 → 顺延到下次（断网/失败自动重试）。
        state.log("warn", "匿名遥测上报失败，样本顺延到下次上报");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_best_chooses_lowest_latency_reachable() {
        let probes = vec![
            RegionProbe { region: "eu".into(), host: "".into(), ok: true, code: 200, latency_ms: 320 },
            RegionProbe { region: "us".into(), host: "".into(), ok: true, code: 200, latency_ms: 180 },
        ];
        assert_eq!(pick_best(&probes).as_deref(), Some("us"));
    }

    #[test]
    fn pick_best_skips_unreachable() {
        let probes = vec![
            RegionProbe { region: "eu".into(), host: "".into(), ok: false, code: 0, latency_ms: 0 },
            RegionProbe { region: "us".into(), host: "".into(), ok: true, code: 200, latency_ms: 500 },
        ];
        assert_eq!(pick_best(&probes).as_deref(), Some("us"));
    }

    #[test]
    fn pick_best_none_when_all_down() {
        let probes = vec![RegionProbe {
            region: "eu".into(), host: "".into(), ok: false, code: 0, latency_ms: 0,
        }];
        assert_eq!(pick_best(&probes), None);
    }
}
