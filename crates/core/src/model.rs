//! 共享数据模型 —— 全项目唯一事实源，禁止字段漂移。

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// m-team 折扣（free）状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Discount {
    Normal,
    Percent50,
    Percent70,
    Free,
    Free2x,
    Other(String),
}

impl Discount {
    /// 是否为「免下载量」(free / 2x free)。
    pub fn is_free(&self) -> bool {
        matches!(self, Discount::Free | Discount::Free2x)
    }

    /// 上传倍率（用于魔力/上传估算）。
    pub fn upload_multiplier(&self) -> f64 {
        match self {
            Discount::Free2x => 2.0,
            _ => 1.0,
        }
    }

    /// 从 m-team 的 discount 字符串解析。
    pub fn parse(raw: &str) -> Self {
        match raw.to_ascii_uppercase().as_str() {
            "NORMAL" | "" => Discount::Normal,
            "PERCENT_50" | "PERCENT50" => Discount::Percent50,
            "PERCENT_70" | "PERCENT70" => Discount::Percent70,
            "FREE" => Discount::Free,
            "_2X_FREE" | "2X_FREE" | "TWOXFREE" | "_2XFREE" => Discount::Free2x,
            other => Discount::Other(other.to_string()),
        }
    }
}

/// 喂给规则引擎的扁平「站点态」视图。所有字段冗余暴露（spec §7）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentView {
    pub site_id: String,
    pub torrent_id: String,
    pub name: String,
    pub small_descr: String,
    pub size_bytes: u64,
    pub size_gb: f64,
    /// 发布时间，unix 秒。
    pub created_at: i64,
    /// 时龄（秒）= now - created_at。
    pub age_secs: i64,
    pub seeders: u64,
    pub leechers: u64,
    pub completed: u64,
    pub seeder_leecher_ratio: f64,
    pub discount: Discount,
    pub is_free: bool,
    /// 剩余 free 秒数；<= 0 表示无折扣或已过期。
    pub free_remaining_secs: i64,
    pub category: String,
    pub labels: Vec<String>,
    pub topping_level: i64,
    /// 是否官方种子（m-team 官方种子有独立魔力加成，且不受 50 做种上限约束）。
    #[serde(default)]
    pub official: bool,
    /// 站点特有但未建模的原始字段（冗余）。
    pub site_extra: BTreeMap<String, serde_json::Value>,
}

impl TorrentView {
    /// 由原始量构造，自动计算派生字段。
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        site_id: impl Into<String>,
        torrent_id: impl Into<String>,
        name: impl Into<String>,
        small_descr: impl Into<String>,
        size_bytes: u64,
        created_at: i64,
        seeders: u64,
        leechers: u64,
        completed: u64,
        discount: Discount,
        discount_end: i64,
        category: impl Into<String>,
        labels: Vec<String>,
        topping_level: i64,
        now: i64,
        site_extra: BTreeMap<String, serde_json::Value>,
    ) -> Self {
        let is_free = discount.is_free();
        let free_remaining_secs = if is_free && discount_end > 0 {
            (discount_end - now).max(0)
        } else {
            0
        };
        TorrentView {
            site_id: site_id.into(),
            torrent_id: torrent_id.into(),
            name: name.into(),
            small_descr: small_descr.into(),
            size_bytes,
            size_gb: size_bytes as f64 / 1_073_741_824.0,
            created_at,
            age_secs: (now - created_at).max(0),
            seeders,
            leechers,
            completed,
            seeder_leecher_ratio: seeders as f64 / (leechers.max(1) as f64),
            discount,
            is_free,
            free_remaining_secs,
            category: category.into(),
            labels,
            topping_level,
            official: false,
            site_extra,
        }
    }
}

/// 「运行态」在管种子视图 —— 每轮实时拼装，不持久化（spec §2.1 / §4.2）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManagedView {
    pub site_id: String,
    pub torrent_id: String,
    pub info_hash: String,
    pub name: String,
    pub size_bytes: u64,
    pub size_gb: f64,
    pub save_path: String,
    pub state: String,
    pub uploaded_bytes: u64,
    pub ratio: f64,
    pub upload_speed: u64,
    pub seeding_secs: i64,
    pub idle_secs: i64,
    pub min_seed_secs: i64,
    pub target_ratio: f64,
    pub hnr_satisfied: bool,
    pub protected: bool,
    pub discount: Discount,
    pub is_free: bool,
    pub free_remaining_secs: i64,
    pub seeders: u64,
    pub leechers: u64,
    pub upload_per_gb: f64,
    /// 是否官方种子（魔力加成更高且不受 50 做种上限约束）。
    #[serde(default)]
    pub official: bool,
    pub site_extra: BTreeMap<String, serde_json::Value>,
}

/// 用户在站点的统计（仪表盘）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UserStats {
    pub uploaded: u64,
    pub downloaded: u64,
    pub ratio: f64,
    pub bonus: f64,
}

/// 加种来源。
#[derive(Debug, Clone)]
pub enum DownloadSource {
    Url(String),
    Bytes(Vec<u8>),
}

/// 统一标签命名。
pub mod tags {
    pub const ROOT: &str = "autopt";
    pub const PROTECTED: &str = "autopt:protected";
    pub fn site(site_id: &str) -> String {
        format!("autopt:{site_id}")
    }
    pub fn tid(torrent_id: &str) -> String {
        format!("tid:{torrent_id}")
    }
    /// 从标签集合里解析出 `tid:<id>` 的 id。
    pub fn parse_tid(tags: &[String]) -> Option<String> {
        tags.iter()
            .find_map(|t| t.strip_prefix("tid:").map(|s| s.to_string()))
    }
    /// free 到期时间标签 `free_until:<unix秒>`（不用 `autopt:` 前缀，避免与 parse_site 冲突）。
    /// 加种时若为有限期 free，打此标签；监控据此判断 free 是否到期。
    pub fn free_until(unix_secs: i64) -> String {
        format!("free_until:{unix_secs}")
    }
    /// 解析 `free_until:<ts>` 标签为 unix 秒。
    pub fn parse_free_until(tags: &[String]) -> Option<i64> {
        tags.iter()
            .find_map(|t| t.strip_prefix("free_until:").and_then(|s| s.trim().parse::<i64>().ok()))
    }

    /// 从标签集合里解析出 `autopt:<site>` 的 site（排除 root / protected）。
    pub fn parse_site(tags: &[String]) -> Option<String> {
        tags.iter().find_map(|t| {
            t.strip_prefix("autopt:").and_then(|s| {
                if s == "protected" {
                    None
                } else {
                    Some(s.to_string())
                }
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discount_parsing_and_free() {
        assert_eq!(Discount::parse("FREE"), Discount::Free);
        assert_eq!(Discount::parse("_2X_FREE"), Discount::Free2x);
        assert_eq!(Discount::parse("NORMAL"), Discount::Normal);
        assert!(Discount::Free.is_free());
        assert!(Discount::Free2x.is_free());
        assert!(!Discount::Percent50.is_free());
        assert_eq!(Discount::Free2x.upload_multiplier(), 2.0);
    }

    #[test]
    fn torrent_view_derived_fields() {
        let now = 1_000_000;
        let v = TorrentView::build(
            "mteam",
            "42",
            "Some.Release",
            "desc",
            2 * 1_073_741_824, // 2 GiB
            now - 3600,        // 1h ago
            10,
            4,
            100,
            Discount::Free,
            now + 7200, // free 还有 2h
            "Movie",
            vec![],
            0,
            now,
            BTreeMap::new(),
        );
        assert!((v.size_gb - 2.0).abs() < 1e-9);
        assert_eq!(v.age_secs, 3600);
        assert!(v.is_free);
        assert_eq!(v.free_remaining_secs, 7200);
        assert!((v.seeder_leecher_ratio - 2.5).abs() < 1e-9);
    }

    #[test]
    fn free_remaining_zero_when_expired_or_normal() {
        let now = 1_000_000;
        let expired = TorrentView::build(
            "mteam", "1", "n", "", 1, 0, 1, 0, 0, Discount::Free, now - 10, "", vec![], 0, now,
            BTreeMap::new(),
        );
        assert_eq!(expired.free_remaining_secs, 0);
        let normal = TorrentView::build(
            "mteam", "1", "n", "", 1, 0, 1, 0, 0, Discount::Normal, now + 10, "", vec![], 0, now,
            BTreeMap::new(),
        );
        assert_eq!(normal.free_remaining_secs, 0);
        assert!(!normal.is_free);
    }

    #[test]
    fn tag_helpers() {
        assert_eq!(tags::site("mteam"), "autopt:mteam");
        assert_eq!(tags::tid("99"), "tid:99");
        let t = vec![
            "autopt".to_string(),
            "autopt:mteam".to_string(),
            "tid:99".to_string(),
        ];
        assert_eq!(tags::parse_tid(&t), Some("99".to_string()));
        assert_eq!(tags::parse_site(&t), Some("mteam".to_string()));
        assert_eq!(tags::parse_site(&["autopt:protected".to_string()]), None);
    }

    #[test]
    fn free_until_tag_roundtrip_and_no_collision() {
        assert_eq!(tags::free_until(1700000000), "free_until:1700000000");
        let t = vec![
            "autopt".to_string(),
            "autopt:mteam".to_string(),
            "tid:99".to_string(),
            tags::free_until(1700000000),
        ];
        assert_eq!(tags::parse_free_until(&t), Some(1700000000));
        // free_until 标签不应污染 site / tid 解析。
        assert_eq!(tags::parse_site(&t), Some("mteam".to_string()));
        assert_eq!(tags::parse_tid(&t), Some("99".to_string()));
        assert_eq!(tags::parse_free_until(&["autopt".to_string()]), None);
    }
}
