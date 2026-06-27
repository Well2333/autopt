//! 匿名遥测（opt-in，默认关）—— 双区(EU/US)择优。
//!
//! 本阶段仅实现「可达性自检 + 区域择优」：探测两个 PostHog Cloud 公共接入域名的可达性与延迟，
//! 客户端据此择优。**不发送任何遥测数据**，只对公共端点做 HTTP 探测（类似 ping）。
//! 实际事件上报 `/batch/` 与参数拉取 `/flags/` 待两个 PostHog 项目建好、拿到写入 key 后接入。
//! 设计见 `docs/superpowers/specs/2026-06-28-adaptive-templates-and-roi.md`。

use std::time::Duration;

use serde::Serialize;

/// 两个区的公共接入域名（择优用）。
pub const REGIONS: &[(&str, &str)] =
    &[("eu", "https://eu.i.posthog.com"), ("us", "https://us.i.posthog.com")];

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
