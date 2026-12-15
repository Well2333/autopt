//! m-team 站点适配器（spec §3.1）。官方 API：`api.m-team.cc`，`x-api-key` 认证。
//!
//! 解析采用「容错导航」：未建模字段一律塞进 `site_extra`，避免站点改版即崩。

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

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
    /// 下载签名链接不携带 API 密钥，代理与站点请求一致。
    torrent_client: reqwest::Client,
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
        let mut torrent_builder = reqwest::Client::builder().user_agent("autopt/0.1").timeout(Duration::from_secs(30));
        if let Some(p) = proxy.filter(|s| !s.is_empty()) {
            if let Ok(px) = reqwest::Proxy::all(p) { torrent_builder = torrent_builder.proxy(px); }
        }
        let torrent_client = torrent_builder.build()?;
        Ok(MTeamAdapter {
            client,
            torrent_client,
            base: base.trim_end_matches('/').to_string(),
            // 保守限频（m-team 硬规则：绝不过量调用）：搜索与下载令牌都用「容量 1（**无突发**）+ 间隔补充」。
            // 容量 1 + 每 2.5s 补 1 → 搜索严格间隔发出，避免一轮十余次搜索瞬时突发触发站点「請求過於頻繁」。
            // 原 per_minute(20) 容量 20 会让整轮 ~10 次搜索瞬间打满 → 必被限频。
            search_limiter: Arc::new(TokenBucket::new(1.0, 0.4)),
            // genDlToken 是逐种循环调用：free 窗口里一轮可放行上百个，原 per_minute(30) 容量 30 会
            // 前 30 个下载令牌无间隔连发 → 触发限频（且 gen_download 无退避）。改为容量 1 + 每 2s 补 1。
            dl_limiter: Arc::new(TokenBucket::new(1.0, 0.5)),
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
        let mut body = serde_json::json!({
            "mode": q.mode.clone().unwrap_or_else(|| "normal".to_string()),
            "categories": q.categories,
            "keyword": q.keyword.clone().unwrap_or_default(),
            "pageNumber": if q.page == 0 { 1 } else { q.page },
            "pageSize": if q.page_size == 0 { 50 } else { q.page_size },
        });
        // 排序：显式给定才带 sortField/sortDirection；**两者都缺省时整体省略**，走站点默认排序——
        // 默认排序会把「置顶/促销」种排在最前，而魔力商城单种免费(mallSingleFree)期间的种子正是被置顶的，
        // 故缺省排序是发现这类「折扣字段仍是 PERCENT_50 但实际免费」种子的关键 pass（按最新/最大排序检索不到）。
        if let Some(f) = q.sort_field.as_ref().filter(|s| !s.is_empty()) {
            body["sortField"] = serde_json::Value::String(f.clone());
            body["sortDirection"] =
                serde_json::Value::String(q.sort_dir.clone().unwrap_or_else(|| "DESC".to_string()));
        }
        // 折扣过滤（如 FREE）：站点级免费种不在最新/最大排序里，必须按折扣过滤才能检索到。
        if let Some(d) = q.discount.as_ref().filter(|s| !s.is_empty()) {
            body["discount"] = serde_json::Value::String(d.clone());
        }
        // 官方组过滤：m-team 搜索原生支持 teams 过滤（2026-07-06 前端源码+实测确证，字符串数组）。
        // 官方组 = MTeam(9)/MWeb(44)，与 official 判定(status.team)同源。
        if q.official_only {
            body["teams"] = serde_json::json!(["9", "44"]);
        }
        let url = format!("{}/api/torrent/search", self.base);
        // 限频重试：m-team 对突发请求返回「請求過於頻繁」(code 1)。每轮多区多 pass 共十余次搜索，
        // 仅靠令牌桶间隔仍可能撞上站点滚动窗口——撞上时退避重试（而非让该 pass 直接失败、令整区零候选，
        // 尤其成人区永远排在 normal 之后最易被饿死）。
        // 限频重试**仅一次**且退避较长（8s）：撞限频说明站点滚动窗口已满，多次快速重试只会火上浇油；
        // 单次长退避给窗口留出恢复时间，仍失败则交由「交错 + 下一轮扫描」补偿，不放大请求量。
        let mut resp: Value = Value::Null;
        for attempt in 0..2u32 {
            if attempt > 0 {
                tokio::time::sleep(Duration::from_secs(8)).await;
                self.search_limiter.acquire().await;
            }
            resp = self
                .client
                .post(&url)
                .json(&body)
                .send()
                .await?
                .error_for_status()?
                .json()
                .await?;
            if is_throttled(&resp) && attempt == 0 {
                continue;
            }
            break;
        }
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
            .ok_or_else(|| anyhow::anyhow!("genDlToken 未返回下载链接"))?;
        // 下载器可能无法解析站点域名；URL 的异步接收成功不等于真正载入。
        // 在 autopt 侧取回并验证文件，完成后才允许以旧换新删除旧种。
        let mut response = self.torrent_client.get(dl).send().await
            .map_err(reqwest::Error::without_url)?.error_for_status().map_err(reqwest::Error::without_url)?;
        let max = autopt_core::metainfo::MAX_TORRENT_BYTES;
        anyhow::ensure!(response.content_length().map(|n| n <= max as u64).unwrap_or(true), "种子文件超过 32MiB");
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(reqwest::Error::without_url)? {
            anyhow::ensure!(bytes.len().saturating_add(chunk.len()) <= max, "种子文件超过 32MiB");
            bytes.extend_from_slice(&chunk);
        }
        autopt_core::metainfo::torrent_info_hash(&bytes)?;
        Ok(DownloadSource::Bytes(bytes))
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

    /// m-team / NexusPHP 做种魔力标定。
    fn magic_model(&self) -> autopt_core::magic::MagicModel {
        autopt_core::magic::MagicModel::mteam()
    }

    /// 从种子名推断是否 m-team 官方组（MTeam/MWeb 发布组，种名后缀 `-MTeam`/`-MWeb`）。
    fn official_from_name(&self, name: &str) -> bool {
        official_from_name(name)
    }
}

/// 从种子名推断是否 m-team 官方组（MTeam/MWeb 发布组，种名后缀 `-MTeam`/`-MWeb`）。
/// 用于**接管的已有种子**没有站点数据(tid)时的官方识别兜底——否则官方种会漏掉有界官方加值(+25%)而被低估。
/// 站点 API 现查到的 `official` 优先级更高（会覆盖本兜底）。
pub(crate) fn official_from_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.contains("-mteam") || n.contains("-mweb")
}

/// 解析 m-team 的 discount 字符串为通用 `Discount`。
fn parse_discount(raw: &str) -> Discount {
    match raw.to_ascii_uppercase().as_str() {
        "NORMAL" | "" => Discount::Normal,
        "PERCENT_50" | "PERCENT50" => Discount::Percent50,
        "PERCENT_70" | "PERCENT70" => Discount::Percent70,
        "FREE" => Discount::Free,
        "_2X_FREE" | "2X_FREE" | "TWOXFREE" | "_2XFREE" => Discount::Free2x,
        other => Discount::Other(other.to_string()),
    }
}

/// 站点限频响应判定：code≠0 且 message 含「频繁/頻繁」（請求過於頻繁）。
fn is_throttled(resp: &Value) -> bool {
    let code_ok = match resp.get("code") {
        Some(Value::String(s)) => s == "0" || s.eq_ignore_ascii_case("success"),
        Some(Value::Number(n)) => n.as_i64() == Some(0),
        _ => true,
    };
    if code_ok {
        return false;
    }
    resp.get("message")
        .and_then(|v| v.as_str())
        .map(|m| m.contains("頻繁") || m.contains("频繁"))
        .unwrap_or(false)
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
    let mut discount = parse_discount(&get_str(&status, "discount"));
    let mut discount_end = parse_datetime(&get_str(&status, "discountEndTime"));
    // 魔力商城单种免费(mallSingleFree)：用户花魔力为单个种子开限时免费，
    // 这是独立于 `discount` 字段的第二套 free 机制——开了 mall 免费后 `discount`
    // 仍可能是 PERCENT_50，但下载量同样归零。只看 discount 会把这类种判成付费而漏掉
    // （成人区大量「免费种」即由此而来）。只要 mallSingleFree.status==ONGOING 且未过期即等效免费。
    if let Some(mall) = status.get("mallSingleFree").filter(|v| v.is_object()) {
        let mall_active = get_str(mall, "status").eq_ignore_ascii_case("ONGOING");
        let mall_end = parse_datetime(&get_str(mall, "endDate"));
        if mall_active && (mall_end == 0 || mall_end > now) && !discount.is_free() {
            discount = Discount::Free;
            discount_end = mall_end; // 0 表示无限期
        }
    }
    let category = get_str(t, "category");
    let team_id = t.get("team").and_then(|v| v.as_i64()).unwrap_or(0);
    // 站点级/分类级促销 `status.promotionRule` —— m-team **全站限免的权威信号**。
    // 全站限免期间，绝大多数种（尤其成人区 89~100%）的 `discount` 字段仍是 PERCENT_50/NORMAL，
    // 但因一条 categories/teams 为空(=全站)、discount=FREE 的 promotionRule 而实际免费。
    // 只看 discount/mallSingleFree 会把这些种全部误判为付费 → 被 is_free 门 + 付费保护挡死（历史反复误报的真因）。
    if let Some((pr_disc, pr_end)) = promotion_free(&status, &category, team_id, now) {
        if !discount.is_free() {
            // 原本非免费 → 促销使其免费，免费到期 = 促销结束时刻。
            discount = pr_disc;
            discount_end = pr_end;
        } else if discount_end > 0 {
            // 已免费且有到期 → 取较晚到期（促销可能延长免费）；无限期(0)保持无限期。
            discount_end = discount_end.max(pr_end);
        }
    }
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

    // 官方种子（独立魔力加成、不受 50 做种上限）。
    // **正确信号 = 发布组 `team`**：经实测 m-team 官方组为 MTeam(team=9)、MWeb(team=44)，
    // 其种子的 `status.pickType` 仍是 "normal"（pickType 并不标识官方，旧逻辑误判，导致官种从未被识别）。
    // 主用 team ID（精确稳定）；辅以名称后缀 `-MTeam`/`-MWeb` 与旧 pickType/标签兜底（team 缺失时）。
    let pick_type = get_str(&status, "pickType");
    let name_l = name.to_lowercase();
    let official = matches!(team_id, 9 | 44)
        || name_l.contains("-mteam")
        || name_l.contains("-mweb")
        || pick_type.eq_ignore_ascii_case("official")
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

/// 解析 `status.promotionRule`（m-team 站点级/分类级促销，全站限免的权威信号）。
///
/// 返回 `Some((discount, end_ts))` 表示该促销**当前生效**且**作用于本种**（即本种此刻免费）；否则 `None`。
/// - 免费性：仅当 `promotionRule.discount` 为 free 类（FREE/2X）才算免费促销。
/// - 生效窗口：`startTime ≤ now ≤ endTime`（二者须可解析）。
/// - 作用范围：`categories` 为空/缺失 = 全站；非空须包含本种 `category`。`teams` 同理（空=全部发布组）。
///   经 500 样本实测：全站限免为 `categories=[] teams=[] discount=FREE` 的单条规则，覆盖 100% 种子。
fn promotion_free(status: &Value, category: &str, team_id: i64, now: i64) -> Option<(Discount, i64)> {
    let pr = status.get("promotionRule").filter(|v| v.is_object())?;
    let disc = parse_discount(&get_str(pr, "discount"));
    if !disc.is_free() {
        return None;
    }
    let start = parse_datetime(&get_str(pr, "startTime"));
    let end = parse_datetime(&get_str(pr, "endTime"));
    if start == 0 || end == 0 || now < start || now > end {
        return None;
    }
    if !array_contains_or_empty_str(pr.get("categories"), category)
        || !array_contains_or_empty_i64(pr.get("teams"), team_id)
    {
        return None;
    }
    Some((disc, end))
}

/// 促销作用域数组匹配（字符串键，如 category）：缺失/空 = 不限（命中）；非空须包含 `needle`。
/// 容忍元素为字符串或数字两种编码。
fn array_contains_or_empty_str(arr: Option<&Value>, needle: &str) -> bool {
    match arr.and_then(|v| v.as_array()) {
        None => true,
        Some(a) if a.is_empty() => true,
        Some(a) => a.iter().any(|x| {
            x.as_str().map(|s| s == needle).unwrap_or(false)
                || x.as_i64().map(|n| n.to_string() == needle).unwrap_or(false)
        }),
    }
}

/// 促销作用域数组匹配（数字键，如 team id）：缺失/空 = 不限（命中）；非空须包含 `needle`。
fn array_contains_or_empty_i64(arr: Option<&Value>, needle: i64) -> bool {
    match arr.and_then(|v| v.as_array()) {
        None => true,
        Some(a) if a.is_empty() => true,
        Some(a) => a.iter().any(|x| {
            x.as_i64().map(|n| n == needle).unwrap_or(false)
                || x.as_str()
                    .and_then(|s| s.parse::<i64>().ok())
                    .map(|n| n == needle)
                    .unwrap_or(false)
        }),
    }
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
    fn official_detected_by_team_id() {
        // 真实数据：MTeam=team 9、MWeb=team 44（pickType 仍是 "normal"，不能据此判官方）。
        let mk = |team: i64, name: &str| {
            json!({"id":"1","name":name,"team":team,"status":{"pickType":"normal","discount":"PERCENT_50"}})
        };
        assert!(parse_torrent(&mk(9, "IPTD-744 1080p-MTeam"), 0).official, "MTeam(9) 应判官方");
        assert!(parse_torrent(&mk(44, "Foo 2160p-MWeb"), 0).official, "MWeb(44) 应判官方");
        assert!(!parse_torrent(&mk(25, "Bar-CatEDU"), 0).official, "CatEDU(25) 非官方");
        // team 缺失但名称后缀是官方组 → 兜底识别。
        let no_team = json!({"id":"2","name":"Baz 1080p-MTeam","status":{"pickType":"normal"}});
        assert!(parse_torrent(&no_team, 0).official, "名称 -MTeam 兜底应判官方");
        // 普通外组、非免费 → 非官方。
        let plain = json!({"id":"3","name":"Qux-HHWEB","status":{"pickType":"normal"}});
        assert!(!parse_torrent(&plain, 0).official);
    }

    #[test]
    fn mall_single_free_counts_as_free() {
        // 真实数据(种 944964)：discount=PERCENT_50 但 mallSingleFree.status=ONGOING → 等效免费。
        let now = parse_datetime("2026-06-30 00:00:00");
        let t = json!({
            "id":"944964","name":"Real Slut Party Siterip","size":"696724229330",
            "category":"429",
            "status":{
                "seeders":"2","leechers":"774","timesCompleted":"9",
                "discount":"PERCENT_50",
                "mallSingleFree":{"status":"ONGOING","endDate":"2026-07-02 10:05:37","isAdult":true}
            }
        });
        let v = parse_torrent(&t, now);
        assert!(v.is_free, "mall 单种免费应判 free");
        assert!(v.free_remaining_secs > 0, "应有剩余 free 时间(取 mall endDate)");

        // 已结束的 mall 免费(EXPIRED 或过期) → 不算 free。
        let ended = json!({
            "id":"1","name":"x","status":{"discount":"PERCENT_50",
                "mallSingleFree":{"status":"EXPIRED","endDate":"2026-06-01 00:00:00"}}
        });
        assert!(!parse_torrent(&ended, now).is_free, "已结束的 mall 免费不算 free");
        // ONGOING 但 endDate 已过 → 不算。
        let stale = json!({
            "id":"2","name":"y","status":{"discount":"NORMAL",
                "mallSingleFree":{"status":"ONGOING","endDate":"2026-06-01 00:00:00"}}
        });
        assert!(!parse_torrent(&stale, now).is_free, "endDate 已过不算 free");
    }

    #[test]
    fn promotion_rule_global_free_overrides_discount() {
        // 全站限免真实编码(500 样本实测)：discount=PERCENT_50/NORMAL 但 promotionRule
        // categories=[] teams=[] discount=FREE 生效中 → 实际免费。此前只看 discount 会误判为付费。
        let now = parse_datetime("2026-07-01 21:00:00");
        let pr = json!({
            "id":"38","categories":[],"teams":[],"discount":"FREE",
            "startTime":"2026-07-01 00:00:00","endTime":"2026-07-03 23:59:59"
        });
        // discount=PERCENT_50 的成人种 → 促销使其免费，到期=促销结束。
        let t = json!({"id":"944964","name":"Adult Pack","category":"429",
            "status":{"discount":"PERCENT_50","promotionRule":pr}});
        let v = parse_torrent(&t, now);
        assert!(v.is_free, "全站促销 → PERCENT_50 种应判 free");
        assert_eq!(v.free_remaining_secs, parse_datetime("2026-07-03 23:59:59") - now);
        // discount=NORMAL 同样被全站促销覆盖为免费。
        let t2 = json!({"id":"1203216","name":"OAE-313","category":"425",
            "status":{"discount":"NORMAL","promotionRule":pr}});
        assert!(parse_torrent(&t2, now).is_free, "全站促销 → NORMAL 种也应判 free");
    }

    #[test]
    fn promotion_rule_scope_and_window_respected() {
        let pr_cat = |cats: serde_json::Value, disc: &str, start: &str, end: &str| {
            json!({"id":"9","categories":cats,"teams":[],"discount":disc,
                "startTime":start,"endTime":end})
        };
        let now = parse_datetime("2026-07-01 21:00:00");
        let mk = |cat: &str, pr: serde_json::Value| {
            json!({"id":"1","name":"x","category":cat,
                "status":{"discount":"NORMAL","promotionRule":pr}})
        };
        // 分类促销命中本种 category → 免费。
        let hit = mk("429", pr_cat(json!(["429","431"]), "FREE", "2026-07-01 00:00:00", "2026-07-03 23:59:59"));
        assert!(parse_torrent(&hit, now).is_free, "category 命中促销应 free");
        // 分类促销不含本种 category → 不免费。
        let miss = mk("402", pr_cat(json!(["429","431"]), "FREE", "2026-07-01 00:00:00", "2026-07-03 23:59:59"));
        assert!(!parse_torrent(&miss, now).is_free, "category 不在促销范围不应 free");
        // 促销窗口未开始 / 已结束 → 不免费。
        let future = mk("429", pr_cat(json!([]), "FREE", "2026-08-01 00:00:00", "2026-08-03 23:59:59"));
        assert!(!parse_torrent(&future, now).is_free, "未开始的促销不算 free");
        let past = mk("429", pr_cat(json!([]), "FREE", "2026-06-01 00:00:00", "2026-06-03 23:59:59"));
        assert!(!parse_torrent(&past, now).is_free, "已结束的促销不算 free");
        // 促销 discount 非免费(如 PERCENT_50) → 不算免费。
        let half = mk("429", pr_cat(json!([]), "PERCENT_50", "2026-07-01 00:00:00", "2026-07-03 23:59:59"));
        assert!(!parse_torrent(&half, now).is_free, "非免费促销不算 free");
    }

    #[test]
    fn promotion_rule_keeps_later_end_and_unlimited() {
        let now = parse_datetime("2026-07-01 21:00:00");
        let pr = json!({"id":"38","categories":[],"teams":[],"discount":"FREE",
            "startTime":"2026-07-01 00:00:00","endTime":"2026-07-03 23:59:59"});
        // 本种自带 FREE 且到期更晚 → 保留更晚的到期（促销不收窄）。
        let later = json!({"id":"1","name":"x","category":"401",
            "status":{"discount":"FREE","discountEndTime":"2026-07-10 00:00:00","promotionRule":pr}});
        assert_eq!(parse_torrent(&later, now).free_remaining_secs,
                   parse_datetime("2026-07-10 00:00:00") - now, "取较晚到期");
        // 无限期 mall 免费(discount_end=0) + 促销 → 保持无限期(FREE_UNLIMITED_SECS)。
        let unlimited = json!({"id":"2","name":"y","category":"429",
            "status":{"discount":"PERCENT_50","promotionRule":pr,
                "mallSingleFree":{"status":"ONGOING","endDate":""}}});
        let v = parse_torrent(&unlimited, now);
        assert!(v.is_free);
        assert_eq!(v.free_remaining_secs, autopt_core::FREE_UNLIMITED_SECS, "无限期 mall 不被促销收窄");
    }

    #[test]
    fn check_api_code_detects_error() {
        assert!(check_api_code(&json!({"code":"0"})).is_ok());
        assert!(check_api_code(&json!({"code":0})).is_ok());
        assert!(check_api_code(&json!({"code":"1","message":"bad"})).is_err());
    }

    #[test]
    fn throttle_detected_for_retry() {
        assert!(is_throttled(&json!({"code":"1","message":"請求過於頻繁"})), "繁体限频应判 throttle");
        assert!(is_throttled(&json!({"code":1,"message":"请求过于频繁"})), "简体限频应判 throttle");
        assert!(!is_throttled(&json!({"code":"0","message":"SUCCESS"})), "成功不算 throttle");
        assert!(!is_throttled(&json!({"code":"1","message":"種子未找到"})), "其他错误不重试");
    }

    #[test]
    fn discount_parsing() {
        // 折扣解析（原 core `Discount::parse`）迁至站点适配器。
        assert_eq!(parse_discount("FREE"), Discount::Free);
        assert_eq!(parse_discount("_2X_FREE"), Discount::Free2x);
        assert_eq!(parse_discount("NORMAL"), Discount::Normal);
        assert_eq!(parse_discount(""), Discount::Normal);
        assert_eq!(parse_discount("PERCENT_50"), Discount::Percent50);
        assert_eq!(parse_discount("PERCENT_70"), Discount::Percent70);
    }

    #[test]
    fn official_from_name_detects_mteam_groups() {
        // 官方组识别（原 core `official_from_name`）迁至站点适配器。
        assert!(official_from_name("SONE-434.2024.2160p.DMM.WEB-DL-MTeam"));
        assert!(official_from_name("Foo 1080p-MWeb"));
        assert!(official_from_name("bar-mteam.mkv")); // 大小写不敏感
        assert!(!official_from_name("Some.Release-HHWEB"));
        assert!(!official_from_name("plain name"));
    }
}
