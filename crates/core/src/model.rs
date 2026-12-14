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
}

/// 「无限期免费」的剩余免费秒数代理值（≈10 年）。
///
/// m-team 的 mallSingleFree 无到期日（`mall_end==0`）或站点级免费缺失 `discountEndTime` 时，
/// 适配器把 `discount_end` 置 0（见 `site/mteam.rs`「0 表示无限期」）。若据此把
/// `free_remaining_secs` 算成 0，会被准入规则的 `free_remaining_secs > 阈值` 门**反向挡死**
/// （越是无限免费越判 0 秒——成人区大量 mallSingleFree 免费种即因此长期下不到）。
/// 语义上「无限免费」= 免费时间充裕，应给一个**能过阈值门**的大值。
///
/// 用有界常量而非 `i64::MAX`：下游（orchestrator 免费到期对齐）有
/// `(cache_now + free_remaining_secs)/300*300` 之类运算，`i64::MAX` 会溢出 panic/回绕。
/// ~10 年足够大到过任何合理阈值，又远离溢出边界。
pub const FREE_UNLIMITED_SECS: i64 = 3650 * 86_400;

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
        // 免费种：有明确到期(discount_end>0)→算剩余秒；无到期(discount_end<=0，即无限期
        // mallSingleFree/缺失到期时间)→给「无限期」代理大值，避免被 `free_remaining_secs > 阈值`
        // 门反向挡死（关键 bug 修复：过去无限期免费被算成 0 秒，成人区免费种长期下不到）。
        let free_remaining_secs = if is_free {
            if discount_end > 0 {
                (discount_end - now).max(0)
            } else {
                FREE_UNLIMITED_SECS
            }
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
    /// 距实际下载完成的墙钟秒数；未知时为 None，完成宽限保守回退累计做种时长。
    #[serde(default)]
    pub completed_age_secs: Option<i64>,
    /// 下载器加种时刻，仅用于识别删除后重加的生命周期代次（与站点发布时间不同）。
    #[serde(default)]
    pub added_at: i64,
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
    /// 单位空间累计上传量：uploaded_bytes / size_bytes（GiB/GiB，无量纲）。
    pub upload_per_gb: f64,
    /// 是否以“刷上行”为主要目的加入。由持久标签 `autopt:up` 恢复；旧数据/接管种缺失时为 false。
    /// 该字段让上传准入、上传盒冷轮换等策略只与同目标持仓比较，避免魔力种把上传门槛稀释到 0。
    #[serde(default)]
    pub upload_intent: bool,
    /// 明确以魔力为目的收取（autopt:bonus）；缺失目的标签不推断为魔力种。
    #[serde(default)]
    pub bonus_intent: bool,
    /// 是否官方种子（魔力加成更高且不受 50 做种上限约束）。
    #[serde(default)]
    pub official: bool,
    /// 种子年龄(秒)=now−发布时间(站点 createdDate)。用于魔力时间因子。0=未知(视为成熟,不惩罚)。
    #[serde(default)]
    pub age_secs: i64,
    /// 是否**有资格产魔力**。false=永久不完整种(打了 `autopt:partial`、关了高可用文件的刷上行种)——
    /// 站点眼中非 100% 完整、恒产 0 魔力,回收/槽排名一律按零魔力对待(只靠上行维度计价)。默认 true。
    #[serde(default = "default_true")]
    pub magic_eligible: bool,
    /// 完成比 0~1。回收侧据此保护「仍在下载中」的种（删半成品=白下已下字节）。默认 1.0=已完成
    /// （旧数据缺字段时按已完成对待，保持历史回收行为不误保护）。
    #[serde(default = "default_progress")]
    pub progress: f64,
    /// 下载是否已被 autopt 停载（THROTTLED 1B/s 限速 / 暂停）。停载的未完成种**仍可回收**——
    /// 付费止损（规则2 EvaluateByScore）与免费到期清理依赖回收删它们；仅「活跃下载中」的未完成种免死。
    #[serde(default)]
    pub download_halted: bool,
    pub site_extra: BTreeMap<String, serde_json::Value>,
}

fn default_progress() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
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
    use super::Discount;

    pub const ROOT: &str = "autopt";
    pub const PROTECTED: &str = "autopt:protected";
    /// 「魔力保活」强制做种标记：autopt 主动 force-start 的高魔力低上传种，据此跟踪/解除。
    pub const FORCED: &str = "autopt:forced";
    /// 分享率保护限速标记：autopt 因分享率跌破下限而限速下载的种，据此在比率恢复后解除限速。
    pub const THROTTLED: &str = "autopt:throttled";
    /// 下载队列绕过标记：正在下载的托管种 force-start 以绕过下载器队列（大量做种种时新下载会被排队卡住）；
    /// 下完 / 需停载即撤销。与 FORCED（做种保活）分开，避免互相误撤。
    pub const DLFORCE: &str = "autopt:dlforce";
    /// 槽位调度暂存。只恢复带此标签的自动暂停种；不恢复用户手工暂停种。
    pub const QUEUE_HELD: &str = "autopt:queue-held";
    /// 加种目的持久标记:刷上行种(CandKind::Upload)。monitor 据此仅对其做文件优化(关高可用文件),魔力种绝不碰。
    pub const UPLOAD: &str = "autopt:up";
    /// 加种目的持久标记:刷魔力种(CandKind::Bonus)。须下满 100% 才有做种魔力,绝不关文件。
    pub const BONUS: &str = "autopt:bonus";
    /// 文件优化标记:该种被主动关掉了部分(高可用)文件、故意只下子集刷上行。据此**豁免死种检测**(它长期未完成属正常)。
    pub const PARTIAL: &str = "autopt:partial";

    /// 折扣档标签前缀。**每个在管种都应恰有一个 `dlrate_*` 标签;缺失即视为异常**（见自治规范）。
    pub const DLRATE_PREFIX: &str = "dlrate_";

    /// 由折扣 + 到期时间构造 dlrate 档标签：
    /// `dlrate_free_<ts>` / `dlrate_2xfree_<ts>`(限时免费/2x);无到期(永久/未知)→ `dlrate_free`/`dlrate_2xfree`;
    /// `dlrate_half`(50% 下载量)、`dlrate_pct30`(70% off=付30%)、`dlrate_full`(全价/未知保守当全价)。
    pub fn dlrate(discount: &Discount, discount_end: i64) -> String {
        match discount {
            Discount::Free if discount_end > 0 => format!("dlrate_free_{discount_end}"),
            Discount::Free => "dlrate_free".to_string(),
            Discount::Free2x if discount_end > 0 => format!("dlrate_2xfree_{discount_end}"),
            Discount::Free2x => "dlrate_2xfree".to_string(),
            Discount::Percent50 => "dlrate_half".to_string(),
            Discount::Percent70 => "dlrate_pct30".to_string(),
            Discount::Normal | Discount::Other(_) => "dlrate_full".to_string(),
        }
    }

    /// 取种子上的 dlrate 标签（正常至多一个）。
    pub fn parse_dlrate(tags: &[String]) -> Option<&str> {
        tags.iter().map(|s| s.as_str()).find(|t| t.starts_with(DLRATE_PREFIX))
    }

    /// 是否带任意 dlrate 标签（缺失=异常，需补打/核验）。
    pub fn has_dlrate(tags: &[String]) -> bool {
        tags.iter().any(|t| t.starts_with(DLRATE_PREFIX))
    }

    /// 某 dlrate 标签是否表示「免费（免下载量）」（free / 2xfree，含永久与限时）。
    pub fn dlrate_is_free(tag: &str) -> bool {
        tag.starts_with("dlrate_free") || tag.starts_with("dlrate_2xfree")
    }

    /// 从 dlrate 标签解析免费到期 unix 秒：仅 `dlrate_free_<ts>`/`dlrate_2xfree_<ts>` 有；
    /// 永久免费/非免费返回 None。
    pub fn dlrate_expiry(tag: &str) -> Option<i64> {
        for p in ["dlrate_free_", "dlrate_2xfree_"] {
            if let Some(rest) = tag.strip_prefix(p) {
                return rest.trim().parse::<i64>().ok();
            }
        }
        None
    }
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
    /// 解析种子的站点 tid（**唯一真源**）：m-team 等站点把 tid 直接写进种子文件的 `comment` 字段
    /// （qBit/Transmission 列表接口原样返回，零额外请求）。故**纯数字 `comment` 优先**当作 tid；
    /// 否则（空 / 用户备注 / 非 m-team）回退老 `tid:` 标签（向后兼容旧种）。取代散落各处的 `parse_tid` 直用。
    pub fn resolve_tid(comment: &str, tags: &[String]) -> Option<String> {
        let c = comment.trim();
        if !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()) {
            return Some(c.to_string());
        }
        parse_tid(tags)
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

    /// 是否为 autopt 自己生成/管理的标签（清理孤儿标签定义时只动这些，绝不碰用户自建标签）。
    /// 含：根标签 `autopt`、站点 `autopt:<site>`、保护 `autopt:protected`、`tid:<id>`、`free_until:<ts>`。
    pub fn is_autopt_owned(tag: &str) -> bool {
        tag == ROOT
            || tag.starts_with("autopt:")
            || tag.starts_with("tid:")
            || tag.starts_with("free_until:")
            || tag.starts_with(DLRATE_PREFIX)
    }

    /// 从标签集合里解析出 `autopt:<site>` 的 site（排除 root / protected）。
    pub fn parse_site(tags: &[String]) -> Option<String> {
        // `autopt:<x>` 里这些是**控制标签后缀**,不是站点名——必须排除,否则会被误当 site_id
        // (如 autopt:up/bonus/partial/forced/throttled/dlforce)。此前只排除 protected,存在潜在碰撞,此处一并硬化。
        const RESERVED: &[&str] = &[
            "protected", "forced", "throttled", "dlforce", "up", "bonus", "partial",
        ];
        tags.iter().find_map(|t| {
            t.strip_prefix("autopt:").and_then(|s| {
                // 站点 id 绝不含 ':'（真站点名如 mteam）；任何 autopt 子命名空间（acct:/src:/tid 等）
                // 都含 ':' 或在保留控制词表内 → 一律不当作 site_id，防碰撞。
                if RESERVED.contains(&s) || s.contains(':') {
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
    fn dlrate_tag_roundtrip() {
        use tags::*;
        // 构造各档
        assert_eq!(dlrate(&Discount::Free, 1782900000), "dlrate_free_1782900000");
        assert_eq!(dlrate(&Discount::Free, 0), "dlrate_free");
        assert_eq!(dlrate(&Discount::Free2x, 1782900000), "dlrate_2xfree_1782900000");
        assert_eq!(dlrate(&Discount::Free2x, 0), "dlrate_2xfree");
        assert_eq!(dlrate(&Discount::Percent50, 0), "dlrate_half");
        assert_eq!(dlrate(&Discount::Percent70, 0), "dlrate_pct30");
        assert_eq!(dlrate(&Discount::Normal, 0), "dlrate_full");
        assert_eq!(dlrate(&Discount::Other("x".into()), 0), "dlrate_full");
        // 免费判定
        assert!(dlrate_is_free("dlrate_free_123"));
        assert!(dlrate_is_free("dlrate_free"));
        assert!(dlrate_is_free("dlrate_2xfree_123"));
        assert!(!dlrate_is_free("dlrate_half"));
        assert!(!dlrate_is_free("dlrate_full"));
        // 到期解析
        assert_eq!(dlrate_expiry("dlrate_free_1782900000"), Some(1782900000));
        assert_eq!(dlrate_expiry("dlrate_2xfree_1782900000"), Some(1782900000));
        assert_eq!(dlrate_expiry("dlrate_free"), None);
        assert_eq!(dlrate_expiry("dlrate_half"), None);
        // 在标签集合里的检测
        let t = vec!["autopt".to_string(), "dlrate_free_1782900000".to_string()];
        assert!(has_dlrate(&t));
        assert_eq!(parse_dlrate(&t), Some("dlrate_free_1782900000"));
        let t2 = vec!["autopt".to_string(), "tid:42".to_string()];
        assert!(!has_dlrate(&t2)); // 缺 dlrate = 异常信号
        assert_eq!(parse_dlrate(&t2), None);
        // dlrate 标签算 autopt 自有（孤儿清理可管，但绝不碰用户标签）；tid: 仍须被认作自有以回收老标签。
        assert!(is_autopt_owned("dlrate_full"));
        assert!(is_autopt_owned("tid:42"));
        assert!(is_autopt_owned("autopt:src:scan")); // 老 src 标签(已废弃常量)仍经 autopt: 前缀被认作自有→可回收
        assert!(!is_autopt_owned("user-custom-tag"));
    }

    #[test]
    fn resolve_tid_prefers_numeric_comment_then_tag() {
        // 纯数字 comment（m-team 种子文件自带）优先当 tid。
        assert_eq!(tags::resolve_tid("1202558", &[]), Some("1202558".to_string()));
        // 非数字 comment（用户备注）→ 回退老 tid: 标签。
        let t = vec!["autopt".to_string(), "tid:42".to_string()];
        assert_eq!(tags::resolve_tid("我的备注", &t), Some("42".to_string()));
        // 空 comment → 回退 tid: 标签。
        assert_eq!(tags::resolve_tid("", &t), Some("42".to_string()));
        assert_eq!(tags::resolve_tid("  ", &t), Some("42".to_string()));
        // comment 与 tid: 皆无 → None。
        assert_eq!(tags::resolve_tid("", &["autopt".to_string()]), None);
        // 数字 comment 优先于同时存在的 tid: 标签。
        assert_eq!(tags::resolve_tid("99", &t), Some("99".to_string()));
    }

    #[test]
    fn discount_free_and_multiplier() {
        // 折扣**解析**已移至站点适配器（site/mteam.rs）；core 只保留通用语义。
        assert!(Discount::Free.is_free());
        assert!(Discount::Free2x.is_free());
        assert!(!Discount::Percent50.is_free());
        assert_eq!(Discount::Free2x.upload_multiplier(), 2.0);
        assert_eq!(Discount::Normal.upload_multiplier(), 1.0);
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
    fn free_remaining_unlimited_when_no_end() {
        // 无限期免费（mallSingleFree 无到期日 → discount_end==0）：过去被误算成 0 秒、被
        // `free_remaining_secs > 68400` 门挡死；修复后应为 FREE_UNLIMITED_SECS 且远超阈值。
        let now = 1_000_000;
        let unlimited = TorrentView::build(
            "mteam", "1", "n", "", 1, 0, 1, 0, 0, Discount::Free, 0, "", vec![], 0, now,
            BTreeMap::new(),
        );
        assert!(unlimited.is_free);
        assert_eq!(unlimited.free_remaining_secs, FREE_UNLIMITED_SECS);
        assert!(unlimited.free_remaining_secs > 68_400);
        // 下游对齐运算不溢出。
        assert!((now + unlimited.free_remaining_secs).checked_div(300).is_some());
        // 2x free 同样适用。
        let unlimited_2x = TorrentView::build(
            "mteam", "2", "n", "", 1, 0, 1, 0, 0, Discount::Free2x, 0, "", vec![], 0, now,
            BTreeMap::new(),
        );
        assert_eq!(unlimited_2x.free_remaining_secs, FREE_UNLIMITED_SECS);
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
        // 控制标签后缀绝不被当 site：即便它们排在 site 标签之前也不误判(硬化 parse_site 碰撞)。
        for ctrl in ["forced", "throttled", "dlforce", "up", "bonus", "partial"] {
            let mixed = vec![format!("autopt:{ctrl}"), "autopt:mteam".to_string()];
            assert_eq!(tags::parse_site(&mixed), Some("mteam".to_string()), "ctrl={ctrl} 不应被当 site");
        }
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
