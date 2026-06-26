//! m-team 站点适配器（spec §3.1）。官方 API：`api.m-team.cc`，`x-api-key` 认证。
//!
//! 解析采用「容错导航」：未建模字段一律塞进 `site_extra`，避免站点改版即崩。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use chrono::{FixedOffset, NaiveDateTime, TimeZone};
use autopt_core::model::{Discount, DownloadSource, TorrentView, UserStats};
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::Value;

use crate::ratelimit::TokenBucket;
use crate::{SearchQuery, SiteAdapter};

const DEFAULT_BASE: &str = "https://api.m-team.cc";
/// m-team 时间为东八区。
const TZ_EAST8_SECS: i32 = 8 * 3600;

pub struct MTeamAdapter {
    client: reqwest::Client,
    base: String,
    search_limiter: Arc<TokenBucket>,
    dl_limiter: Arc<TokenBucket>,
}

impl MTeamAdapter {
    pub fn new(api_key: &str) -> anyhow::Result<Self> {
        Self::with_base(api_key, DEFAULT_BASE, None)
    }

    pub fn with_base(api_key: &str, base: &str, proxy: Option<&str>) -> anyhow::Result<Self> {
        let mut headers = HeaderMap::new();
        headers.insert("x-api-key", HeaderValue::from_str(api_key)?);
        let mut builder = reqwest::Client::builder()
            .default_headers(headers)
            .user_agent("autopt/0.1")
            .timeout(std::time::Duration::from_secs(30));
        if let Some(p) = proxy.filter(|s| !s.is_empty()) {
            match reqwest::Proxy::all(p) {
                Ok(px) => builder = builder.proxy(px),
                Err(e) => tracing::warn!("m-team 代理无效 {p}: {e}"),
            }
        }
        let client = builder.build()?;
        Ok(MTeamAdapter {
            client,
            base: base.trim_end_matches('/').to_string(),
            // 保守限频：搜索 ~ 每分钟 20 次，下载令牌 ~ 每分钟 30 次
            search_limiter: Arc::new(TokenBucket::per_minute(20.0)),
            dl_limiter: Arc::new(TokenBucket::per_minute(30.0)),
        })
    }

    fn now_secs() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }
}

#[async_trait]
impl SiteAdapter for MTeamAdapter {
    fn id(&self) -> &str {
        "mteam"
    }

    fn detail_url(&self, torrent_id: &str) -> Option<String> {
        // m-team 详情页在 web 站点 kp.m-team.cc（与 api.m-team.cc 不同子域）。
        Some(format!("https://kp.m-team.cc/detail/{torrent_id}"))
    }

    fn tracker_hosts(&self) -> &'static [&'static str] {
        &["tracker.m-team.cc", "m-team.cc"]
    }

    async fn search(&self, q: &SearchQuery) -> anyhow::Result<Vec<TorrentView>> {
        self.search_limiter.acquire().await;
        let body = serde_json::json!({
            "mode": q.mode.clone().unwrap_or_else(|| "normal".to_string()),
            "categories": q.categories,
            "keyword": q.keyword.clone().unwrap_or_default(),
            "pageNumber": if q.page == 0 { 1 } else { q.page },
            "pageSize": if q.page_size == 0 { 50 } else { q.page_size },
            "sortField": q.sort_field.clone().unwrap_or_else(|| "CREATED_DATE".to_string()),
            "sortDirection": q.sort_dir.clone().unwrap_or_else(|| "DESC".to_string()),
        });
        let url = format!("{}/api/torrent/search", self.base);
        let resp: Value = self
            .client
            .post(&url)
            .json(&body)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        check_api_code(&resp)?;
        let now = Self::now_secs();
        let list = resp
            .pointer("/data/data")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(list.iter().map(|t| parse_torrent(t, now)).collect())
    }

    async fn gen_download(&self, torrent_id: &str) -> anyhow::Result<DownloadSource> {
        self.dl_limiter.acquire().await;
        let url = format!("{}/api/torrent/genDlToken", self.base);
        let resp: Value = self
            .client
            .post(&url)
            .form(&[("id", torrent_id)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        check_api_code(&resp)?;
        let dl = resp
            .get("data")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("genDlToken 未返回下载链接: {resp}"))?;
        Ok(DownloadSource::Url(dl.to_string()))
    }

    async fn profile(&self) -> anyhow::Result<Option<UserStats>> {
        let url = format!("{}/api/member/profile", self.base);
        let resp: Value = match self.client.post(&url).send().await {
            Ok(r) => r.error_for_status()?.json().await?,
            Err(e) => {
                tracing::warn!("profile 获取失败: {e}");
                return Ok(None);
            }
        };
        if check_api_code(&resp).is_err() {
            return Ok(None);
        }
        let mc = resp.pointer("/data/memberCount").unwrap_or(&Value::Null);
        let uploaded = get_u64(mc, "uploaded");
        let downloaded = get_u64(mc, "downloaded");
        let bonus = get_f64(mc, "bonus");
        let ratio = if downloaded > 0 {
            uploaded as f64 / downloaded as f64
        } else {
            0.0
        };
        Ok(Some(UserStats {
            uploaded,
            downloaded,
            ratio,
            bonus,
        }))
    }
}

fn check_api_code(resp: &Value) -> anyhow::Result<()> {
    // m-team 成功 code 通常为 "0" 或 0。
    if let Some(code) = resp.get("code") {
        let ok = match code {
            Value::String(s) => s == "0" || s.eq_ignore_ascii_case("success"),
            Value::Number(n) => n.as_i64() == Some(0),
            _ => true,
        };
        if !ok {
            let msg = resp.get("message").and_then(|v| v.as_str()).unwrap_or("");
            anyhow::bail!("m-team API 错误 code={code} message={msg}");
        }
    }
    Ok(())
}

/// 解析单个种子为 TorrentView，未建模字段进 site_extra。
pub fn parse_torrent(t: &Value, now: i64) -> TorrentView {
    let status = t.get("status").cloned().unwrap_or(Value::Null);
    let id = get_str(t, "id");
    let name = get_str(t, "name");
    let small = get_str(t, "smallDescr");
    let size = get_u64(t, "size");
    let created = parse_datetime(&get_str(t, "createdDate"));
    let seeders = get_u64(&status, "seeders");
    let leechers = get_u64(&status, "leechers");
    let completed = get_u64(&status, "timesCompleted");
    let discount = Discount::parse(&get_str(&status, "discount"));
    let discount_end = parse_datetime(&get_str(&status, "discountEndTime"));
    let category = get_str(t, "category");
    let topping = get_str(&status, "toppingLevel")
        .parse::<i64>()
        .unwrap_or(0);

    // labelsNew 是人类可读标签数组；优先用它，回退数值 labels。
    let labels: Vec<String> = t
        .get("labelsNew")
        .or_else(|| t.get("labels"))
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default();

    // 官方种子（独立魔力加成、不受 50 做种上限）：m-team 以 status.pickType 标识取种类型，
    // 另兜底匹配标签中的「官方/official」字样。无法确证字段时优先暴露原始字段供规则匹配。
    let pick_type = get_str(&status, "pickType");
    let official = pick_type.eq_ignore_ascii_case("official")
        || labels.iter().any(|l| l.contains("官方") || l.eq_ignore_ascii_case("official"));

    // site_extra：保留若干常用原始字段（冗余暴露，供规则引擎按需匹配）。
    let mut extra: BTreeMap<String, Value> = BTreeMap::new();
    for key in ["imdb", "douban", "labelsNew", "labels", "discountEndTime", "team", "source", "standard", "medium", "msUp"] {
        if let Some(v) = t.get(key).or_else(|| status.get(key)) {
            extra.insert(key.to_string(), v.clone());
        }
    }
    extra.insert("pickType".into(), Value::String(pick_type));

    let mut tv = TorrentView::build(
        "mteam", id, name, small, size, created, seeders, leechers, completed, discount,
        discount_end, category, labels, topping, now, extra,
    );
    tv.official = official;
    tv
}

/// 解析 "YYYY-MM-DD HH:MM:SS"（东八区）为 unix 秒；失败返回 0。
fn parse_datetime(s: &str) -> i64 {
    if s.trim().is_empty() {
        return 0;
    }
    let offset = FixedOffset::east_opt(TZ_EAST8_SECS).unwrap();
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s.trim(), fmt) {
            if let chrono::LocalResult::Single(dt) = offset.from_local_datetime(&naive) {
                return dt.timestamp();
            }
        }
    }
    0
}

fn get_str(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn get_u64(v: &Value, key: &str) -> u64 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_u64().or_else(|| n.as_i64().map(|i| i.max(0) as u64)).unwrap_or(0),
        Some(Value::String(s)) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

fn get_f64(v: &Value, key: &str) -> f64 {
    match v.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.replace(',', "").parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_datetime_east8() {
        // 2024-01-01 00:00:00 +08:00 == 2023-12-31 16:00:00 UTC == 1704009600
        assert_eq!(parse_datetime("2024-01-01 00:00:00"), 1_704_038_400);
        assert_eq!(parse_datetime(""), 0);
        assert_eq!(parse_datetime("garbage"), 0);
    }

    #[test]
    fn parse_torrent_maps_fields() {
        let now = parse_datetime("2024-01-01 02:00:00"); // 2h after created
        let t = json!({
            "id": "12345",
            "name": "Some.Great.Release.2024",
            "smallDescr": "中字",
            "size": "21474836480",
            "createdDate": "2024-01-01 00:00:00",
            "category": "401",
            "labels": ["官方", "中字"],
            "imdb": "tt9999",
            "status": {
                "seeders": "3",
                "leechers": "10",
                "timesCompleted": "120",
                "discount": "FREE",
                "discountEndTime": "2024-01-02 00:00:00",
                "toppingLevel": "0"
            }
        });
        let v = parse_torrent(&t, now);
        assert_eq!(v.torrent_id, "12345");
        assert_eq!(v.size_bytes, 21_474_836_480);
        assert!((v.size_gb - 20.0).abs() < 1e-9);
        assert_eq!(v.seeders, 3);
        assert_eq!(v.leechers, 10);
        assert_eq!(v.completed, 120);
        assert!(v.is_free);
        assert_eq!(v.age_secs, 7200);
        assert!(v.free_remaining_secs > 0);
        assert_eq!(v.labels, vec!["官方", "中字"]);
        assert!(v.site_extra.contains_key("imdb"));
    }

    #[test]
    fn parse_torrent_tolerates_missing() {
        let v = parse_torrent(&json!({"id": 7}), 1000);
        assert_eq!(v.torrent_id, "7");
        assert_eq!(v.size_bytes, 0);
        assert!(!v.is_free);
    }

    #[test]
    fn check_api_code_detects_error() {
        assert!(check_api_code(&json!({"code":"0"})).is_ok());
        assert!(check_api_code(&json!({"code":0})).is_ok());
        assert!(check_api_code(&json!({"code":"1","message":"bad"})).is_err());
    }
}
