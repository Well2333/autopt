//! 全站限免（site-wide free）窗口：**由用户自定时间窗**（不再自动判断）+ 激进抢种策略覆盖
//! + 该窗口下的**搜索发现策略**（纯逻辑，可单测；CLAUDE.md §8）。
//!
//! 背景：m-team 等站点会不定时开「全站限时免费」。是否处于 free 窗口**由用户设定时间**决定
//! （准确、零误判、零额外 API），autopt 在窗口内：
//! 1. 用更激进的**搜索发现**（多翻几页大体积种 + 冷门）把高魔力价值种（大/冷/官方）挖出来；
//! 2. 对自适应 κ 产出的策略叠加「偏魔力·放宽准入·加大抓取额度·放宽下载门控」覆盖。
//!
//! 落地测试在真实 free 窗口由用户设定时间触发。

use serde::{Deserialize, Serialize};

use crate::scoring::{self, Objective, ScoringWeights};

/// 用户设定的一个 free 时间窗（unix 秒，左闭右开 [start, end)）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TimeRange {
    pub start: i64,
    pub end: i64,
}

/// 全站 free 配置（serde 默认=出厂值，可经 config / WebUI 在线改）。含 Vec → 不是 Copy。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FreeWindowConsts {
    /// 是否启用全站 free 专项优化（总开关）。默认 false。
    #[serde(default)]
    pub enabled: bool,
    /// 用户自定的 free 时间窗列表；当前时刻落入任一窗即视为「全站 free 生效」。
    #[serde(default)]
    pub windows: Vec<TimeRange>,

    // —— 搜索发现（窗口内更激进地挖大/冷种）——
    /// free 窗口内「按体积降序」额外多翻的页数（每页 100）。默认 3。
    #[serde(default = "d_discover_pages")]
    pub discover_pages: u32,

    // —— 策略覆盖（激进程度；默认温和，真实窗口期联调）——
    /// 权重向 MaxBonus(魔力优先) 拉拢的比例 [0,1]。默认 0.6。
    #[serde(default = "d_bonus_pull")]
    pub bonus_pull: f64,
    /// 有效严格度乘子（放宽准入收更多大/冷/官方种）。默认 0.5。
    #[serde(default = "d_strict_mult")]
    pub strictness_mult: f64,
    /// 有效严格度下限。默认 10。
    #[serde(default = "d_strict_floor")]
    pub strictness_floor: u8,
    /// 上行配额上限（把名额更多让给魔力类；base<100 时取 min）。默认 25。
    #[serde(default = "d_share_cap")]
    pub share_cap: u8,
    /// 每轮加种数乘子。默认 2.0。
    #[serde(default = "d_add_mult")]
    pub add_mult: f64,
    /// 每轮加种数绝对上限。默认 20。
    #[serde(default = "d_add_cap")]
    pub add_cap: u32,
}

fn d_discover_pages() -> u32 { 3 }
fn d_bonus_pull() -> f64 { 0.6 }
fn d_strict_mult() -> f64 { 0.5 }
fn d_strict_floor() -> u8 { 10 }
fn d_share_cap() -> u8 { 25 }
fn d_add_mult() -> f64 { 2.0 }
fn d_add_cap() -> u32 { 20 }

impl Default for FreeWindowConsts {
    fn default() -> Self {
        FreeWindowConsts {
            enabled: false,
            windows: Vec::new(),
            discover_pages: d_discover_pages(),
            bonus_pull: d_bonus_pull(),
            strictness_mult: d_strict_mult(),
            strictness_floor: d_strict_floor(),
            share_cap: d_share_cap(),
            add_mult: d_add_mult(),
            add_cap: d_add_cap(),
        }
    }
}

impl FreeWindowConsts {
    /// 夹紧到安全范围。
    pub fn clamped(&self) -> Self {
        FreeWindowConsts {
            enabled: self.enabled,
            // 丢弃非法窗（end<=start）。
            windows: self.windows.iter().copied().filter(|w| w.end > w.start).collect(),
            discover_pages: self.discover_pages.clamp(0, 20),
            bonus_pull: self.bonus_pull.clamp(0.0, 1.0),
            strictness_mult: self.strictness_mult.clamp(0.0, 1.0),
            strictness_floor: self.strictness_floor.min(100),
            share_cap: self.share_cap.min(100),
            add_mult: self.add_mult.clamp(1.0, 10.0),
            add_cap: self.add_cap.clamp(1, 200),
        }
    }

    /// 当前时刻 `now`(unix 秒)是否处于用户设定的 free 窗口内。
    pub fn active_at(&self, now: i64) -> bool {
        self.enabled && self.windows.iter().any(|w| w.end > w.start && now >= w.start && now < w.end)
    }

    /// 若正处于某个 free 窗口内，返回**距该窗口结束还剩多少秒**（未启用/不在窗口内→None）。
    /// 供加种侧「限免临近结束时只收下得完的种」用——窗口一结束全站免费即止，未下完的尾巴会被计量。
    pub fn remaining_at(&self, now: i64) -> Option<i64> {
        if !self.enabled {
            return None;
        }
        self.windows
            .iter()
            .filter(|w| w.end > w.start && now >= w.start && now < w.end)
            .map(|w| w.end - now)
            .min()
    }
}

/// 一条搜索发现 pass（每个分区按此 (折扣过滤, 排序字段, 方向, 页码) 各发一次搜索）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchPlan {
    /// 折扣过滤：`Some("FREE")` 只检索免费种；None=不过滤。
    pub discount: Option<&'static str>,
    /// 排序字段；`None`=省略排序走站点默认（置顶/促销在前，用于发现魔力商城单种免费种）。
    pub sort_field: Option<&'static str>,
    pub sort_dir: Option<&'static str>,
    pub page: u32,
    /// true=可靠基础 pass（综合区失败应中止本轮）；false=发现 pass（best-effort，失败仅跳过）。
    pub base: bool,
    /// 只搜官方组（站点适配器翻译，m-team → teams=[9,44]；不支持的站点忽略）。官方种=魔力核心，深挖专属。
    pub official_only: bool,
}

/// 便捷构造：默认非官方过滤的发现 pass。
const fn plan(
    discount: Option<&'static str>,
    sort_field: Option<&'static str>,
    sort_dir: Option<&'static str>,
    page: u32,
    base: bool,
) -> SearchPlan {
    SearchPlan { discount, sort_field, sort_dir, page, base, official_only: false }
}

/// 扫描深度档（2026-07 扫描拆分：**上行浅扫高频 · 魔力深挖低频**）。
///
/// 背景：上行候选只在「最新 free」里、时效敏感须高频；魔力候选（大免费/冷门稀缺）是慢变量、
/// 每 15 分钟重扫同一页纯属浪费，且非限免期第 2 页以后永远看不到。拆分后总请求量**下降**
/// （浅扫 2 pass×高频 + 深挖 4+ pass×低频 < 原 3 pass×高频），发现深度反而 ×3。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanDepth {
    /// 浅扫（scan_cron 高频）：追新 + 商城限免发现，2 pass/区。
    Shallow,
    /// 深挖（deep_scan_cron 低频）：翻页大免费种 + 冷门稀缺种。限免窗口内应跳过（浅扫已全覆盖）。
    Deep,
    /// 全量（=拆分前的历史 3 pass 集）：手动扫描/dry-run/未启用深挖时用。
    Full,
}

/// 按扫描深度规划本轮**每个分区**要发的搜索 pass（纯逻辑）。
/// `fw_active` 时一律返回限免激进全集（浅扫轮直接跑全集；**深挖轮由调用方跳过**，避免双倍烧限频）。
/// `allow_paid`：账号允许付费下载且各保护门当前全过——深挖才追加「不限折扣·最大」挖大付费种
/// （关付费时该 pass 的非免费结果注定全被挡，纯浪费限频预算）。
///
/// 深挖 pass 集设计依据（2026-07-06 前端源码+实测确证的 API 能力）：
/// - 站点魔力公式结论「收益主要来自**大、冷门、官方**的种」→ 官方组专属 pass（teams 过滤）
///   直击核心：官方大种(体积超线性) + 官方冷门(rarity 高、官方极少断源——比全站 SEEDERS ASC
///   第 1 页全是 0 源死种被预筛扔掉要准得多)；
/// - `LEECHERS DESC` 是需求热度的直接排序（上传量最佳代理），挖「发布已久但仍被抢」的老热种
///   （不在浅扫「最新」里）；
/// - 全站 `SEEDERS ASC` 第 1 页几乎全是 0 源死种（预筛全扔），已废弃。
pub fn search_plans_for(
    depth: ScanDepth,
    fw_active: bool,
    fw_discover_pages: u32,
    deep_pages: u32,
    allow_paid: bool,
) -> Vec<SearchPlan> {
    if fw_active {
        return search_plans(true, fw_discover_pages);
    }
    match depth {
        ScanDepth::Full => search_plans(false, fw_discover_pages),
        ScanDepth::Shallow => vec![
            // ①最新(base)——新种 leecher 最多(刷上行)，新免费种/新官方种都在其中，时效敏感。
            plan(None, Some("CREATED_DATE"), Some("DESC"), 1, true),
            // ②默认排序——魔力商城单种免费(mallSingleFree)靠置顶发现，限时短，必须留在高频轮。
            plan(None, None, None, 1, false),
        ],
        ScanDepth::Deep => {
            let mut plans: Vec<SearchPlan> = vec![
                // ③官方·最大——魔力核心（官方体积超线性、无 50 槽上限）。免费的直接收；
                //   非免费的由付费门裁决（关付费时被挡，不白占 pass 数所以放最前不亏——官方免费也在其中）。
                SearchPlan { discount: None, sort_field: Some("SIZE"), sort_dir: Some("DESC"), page: 1, base: false, official_only: true },
                // ④官方·最冷门——稀有价值(rarity)最准的挖法：官方组几乎不断源，避开全站 0 源垃圾页。
                SearchPlan { discount: None, sort_field: Some("SEEDERS"), sort_dir: Some("ASC"), page: 1, base: false, official_only: true },
                // ⑤需求最热——LEECHERS DESC 挖「发布已久仍被抢」的老热种（上传价值，浅扫最新覆盖不到）。
                plan(None, Some("LEECHERS"), Some("DESC"), 1, false),
            ];
            // ⑥免费·最大 p1..N——大体积免费种(高魔力)覆盖前 N×100 名。
            for p in 1..=deep_pages.clamp(1, 10) {
                plans.push(plan(Some("FREE"), Some("SIZE"), Some("DESC"), p, false));
            }
            // ⑦不限折扣·最大——挖全站大付费种（仅付费门全过时值得发这次请求）。
            if allow_paid {
                plans.push(plan(None, Some("SIZE"), Some("DESC"), 1, false));
            }
            plans
        }
    }
}

/// 规划本轮**每个分区**要发的搜索 pass（纯逻辑）。
/// 关键：**免费种通常不在「最新/最大」排序里**（站点新种多为非免费），必须用 `discount=FREE` 过滤
/// 才能检索到（成人区等可有上千个免费种）。故每轮：
/// - 最新（任意折扣，可靠基础）+ 最大（任意折扣，挖大官方非免费种供已开「非免费下载」者）；
/// - **免费·最大** + **免费·最新**（主力：免费种零下载成本，是默认抓取对象）；
/// - free 窗口（全站免费时折扣过滤无意义）：再多翻 `discover_pages` 页大种 + 一页最冷门。
///
/// 除最新基础 pass 外都是 best-effort（某排序/过滤不被站点支持则跳过、降级）。
pub fn search_plans(free_active: bool, discover_pages: u32) -> Vec<SearchPlan> {
    // **精简到 3 个 pass**（每轮每区）：站点限频很紧，加上「交错各区轮发」，passes 越少越不易把后面的区
    // (成人区永远第二)饿死。pass 顺序＝优先级，靠前者先发、撞限频时只牺牲末尾：
    // ①最新(base，不限折扣)——新种 leecher 最多(刷上行)，且新免费种亦在其中(故无需单独「免费·最新」)；
    // ②默认排序(省略 sortField)——站点把置顶/促销种排前，魔力商城单种免费(mallSingleFree)种正是被置顶的，
    //   按最新/最大/FREE 过滤都检索不到(成人区大量「免费」即此类)，是发现商城限免的关键 pass；
    // ③免费·最大——大体积站点级免费种(高魔力)，不在「最新」里。
    // (移除原「免费·最新」=与 base 最新重叠；移除「最大·不限折扣」=仅付费下载时有意义、默认关，省限频预算。)
    let mut plans = vec![
        plan(None, Some("CREATED_DATE"), Some("DESC"), 1, true),
        plan(None, None, None, 1, false),
        plan(Some("FREE"), Some("SIZE"), Some("DESC"), 1, false),
    ];
    if free_active {
        for p in 2..=discover_pages.max(1) {
            plans.push(plan(None, Some("SIZE"), Some("DESC"), p, false));
        }
        plans.push(plan(None, Some("SEEDERS"), Some("ASC"), 1, false));
    }
    plans
}

/// 窗口生效时对自适应产出的策略做激进覆盖（纯逻辑）。在 κ 输出之上叠加，不改 κ。
#[derive(Debug, Clone, Copy)]
pub struct FreeOverride {
    pub weights: ScoringWeights,
    pub strictness: u8,
    pub upload_share: u8,
    pub max_add: u32,
    /// 是否放宽下载带宽门控。**限免自动调整**：不放宽——加种须在 `deadline_secs`（窗口结束）前下完。
    pub relax_fit: bool,
    /// 加种带宽门控的「下完期限」秒数 = **距限免窗口结束的剩余时间**（窗口一结束全站免费即止，
    /// 未下完的尾巴会被计量）。加种侧据此只收下得完的种；越临近结束越严。
    pub deadline_secs: i64,
}

/// 距窗口结束不足此秒数时，加种放大开始线性 taper 回落到「不放大」——临近结束别再抢下下不完的种。
const END_TAPER_REF_SECS: f64 = 6.0 * 3600.0;

/// 计算覆盖后的有效策略。`base_*`=自适应/账号给出的基础值；`remaining_secs`=距窗口结束剩余秒数。
/// **限免临近结束的收尾控制是本自动调整逻辑的一部分**（非一次性任务）：既 taper 加种放大、
/// 又把「下完期限」设为窗口剩余时间交给加种带宽门控。
pub fn apply_override(
    base_weights: &ScoringWeights,
    base_strictness: u8,
    base_share: u8,
    base_max_add: u32,
    k: &FreeWindowConsts,
    remaining_secs: i64,
) -> FreeOverride {
    let k = k.clamped();
    let weights = scoring::lerp_weights(base_weights, &Objective::MaxBonus.weights(), k.bonus_pull);
    let strictness = ((base_strictness as f64 * k.strictness_mult).round() as i64)
        .clamp(k.strictness_floor as i64, base_strictness as i64)
        .max(0) as u8;
    let upload_share = match base_share {
        0 => 0,
        100 => 100,
        _ => base_share.min(k.share_cap),
    };
    // 临近结束 taper：剩余时间越少，加种放大越回落到基准（下不完的别开）。
    let taper = (remaining_secs.max(0) as f64 / END_TAPER_REF_SECS).clamp(0.0, 1.0);
    let eff_mult = 1.0 + (k.add_mult - 1.0) * taper;
    let max_add = ((base_max_add as f64 * eff_mult).round() as u32).clamp(1, k.add_cap);
    FreeOverride { weights, strictness, upload_share, max_add, relax_fit: false, deadline_secs: remaining_secs.max(0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k() -> FreeWindowConsts {
        FreeWindowConsts { enabled: true, ..Default::default() }
    }

    #[test]
    fn remaining_at_reports_secs_to_window_end() {
        let mut kk = k();
        kk.windows = vec![TimeRange { start: 1000, end: 2000 }];
        assert_eq!(kk.remaining_at(1500), Some(500), "窗内→距结束秒数");
        assert_eq!(kk.remaining_at(1999), Some(1), "临近结束");
        assert_eq!(kk.remaining_at(2000), None, "窗终(开区间)→None");
        assert_eq!(kk.remaining_at(999), None, "窗前→None");
        let mut off = kk.clone();
        off.enabled = false;
        assert_eq!(off.remaining_at(1500), None, "未启用→None");
    }

    #[test]
    fn active_only_inside_window_when_enabled() {
        let mut kk = k();
        kk.windows = vec![TimeRange { start: 1000, end: 2000 }];
        assert!(!kk.active_at(999), "窗前");
        assert!(kk.active_at(1000), "窗起(闭)");
        assert!(kk.active_at(1500), "窗内");
        assert!(!kk.active_at(2000), "窗终(开)");
        assert!(!kk.active_at(2001), "窗后");
    }

    #[test]
    fn disabled_never_active() {
        let mut kk = k();
        kk.enabled = false;
        kk.windows = vec![TimeRange { start: 0, end: i64::MAX }];
        assert!(!kk.active_at(1500));
    }

    #[test]
    fn multiple_windows() {
        let mut kk = k();
        kk.windows = vec![TimeRange { start: 100, end: 200 }, TimeRange { start: 500, end: 600 }];
        assert!(kk.active_at(150));
        assert!(!kk.active_at(300));
        assert!(kk.active_at(550));
    }

    #[test]
    fn clamped_drops_invalid_windows() {
        let mut kk = k();
        kk.windows = vec![TimeRange { start: 100, end: 50 }, TimeRange { start: 10, end: 20 }];
        assert_eq!(kk.clamped().windows.len(), 1);
    }

    #[test]
    fn plans_include_free_filter_when_not_free() {
        let p = search_plans(false, 3);
        // 精简后：最新(base) + 默认排序(商城限免发现) + 免费·最大 = 3
        assert_eq!(p.len(), 3);
        assert!(p[0].base && p[0].sort_field == Some("CREATED_DATE") && p[0].discount.is_none());
        // 必含按 FREE 过滤的 pass（站点级免费种不在最新排序里）。
        assert!(p.iter().any(|x| x.discount == Some("FREE") && x.sort_field == Some("SIZE")));
        // 必含默认排序 pass（sort_field=None）：发现 mallSingleFree 置顶种。
        assert!(p.iter().any(|x| x.sort_field.is_none() && x.discount.is_none()), "缺默认排序发现 pass");
        assert_eq!(p.iter().filter(|x| x.base).count(), 1, "仅最新是可靠基础 pass");
    }

    #[test]
    fn plans_expand_during_free() {
        let p = search_plans(true, 3);
        // 3 基础 + 体积页2,3 + 冷门 = 6
        assert_eq!(p.len(), 6);
        // 体积·不限折扣：free 窗口翻页 p2,p3（基础集已无 p1 的不限折扣 SIZE）。
        assert!(p.iter().filter(|x| x.sort_field == Some("SIZE") && x.discount.is_none()).count() == 2);
        assert!(p.iter().any(|x| x.sort_field == Some("SEEDERS") && x.sort_dir == Some("ASC")));
        assert!(p.iter().any(|x| x.discount == Some("FREE")));
        assert!(p.iter().any(|x| x.sort_field.is_none()), "默认排序 pass 仍在");
    }

    #[test]
    fn scan_depth_plan_sets() {
        // 浅扫：最新(base) + 默认排序，2 pass；不含 FREE·SIZE。
        let sh = search_plans_for(ScanDepth::Shallow, false, 6, 3, false);
        assert_eq!(sh.len(), 2);
        assert!(sh[0].base && sh[0].sort_field == Some("CREATED_DATE"));
        assert!(sh.iter().any(|p| p.sort_field.is_none()), "商城限免发现必须留在浅扫");
        assert!(!sh.iter().any(|p| p.discount == Some("FREE")));
        // 深挖（关付费）：官方·最大 + 官方·冷门 + LEECHERS 热度 + FREE·SIZE p1..3 = 6 pass，全 best-effort。
        let dp = search_plans_for(ScanDepth::Deep, false, 6, 3, false);
        assert_eq!(dp.len(), 6);
        assert_eq!(dp.iter().filter(|p| p.official_only).count(), 2, "官方专属 2 pass");
        assert!(dp.iter().any(|p| p.official_only && p.sort_field == Some("SIZE")));
        assert!(dp.iter().any(|p| p.official_only && p.sort_field == Some("SEEDERS") && p.sort_dir == Some("ASC")));
        assert!(dp.iter().any(|p| p.sort_field == Some("LEECHERS") && p.sort_dir == Some("DESC")));
        assert_eq!(dp.iter().filter(|p| p.discount == Some("FREE") && p.sort_field == Some("SIZE")).count(), 3);
        assert!(!dp.iter().any(|p| !p.official_only && p.sort_field == Some("SEEDERS")), "全站 SEEDERS ASC(0源垃圾页)已废弃");
        assert!(dp.iter().all(|p| !p.base));
        // 深挖（开付费）：追加「不限折扣·最大」= 7 pass。
        let dpp = search_plans_for(ScanDepth::Deep, false, 6, 3, true);
        assert_eq!(dpp.len(), 7);
        assert!(dpp.iter().any(|p| p.discount.is_none() && !p.official_only && p.sort_field == Some("SIZE")));
        // 深挖页数夹紧 [1,10]。
        assert_eq!(search_plans_for(ScanDepth::Deep, false, 6, 0, false).len(), 4, "0 页→夹到 1 页 FREE");
        // Full = 历史 3 pass 集。
        assert_eq!(search_plans_for(ScanDepth::Full, false, 6, 3, false), search_plans(false, 6));
        // 限免窗口：任何深度都返回激进全集（深挖轮由调用方跳过）。
        assert_eq!(search_plans_for(ScanDepth::Shallow, true, 6, 3, false), search_plans(true, 6));
        assert_eq!(search_plans_for(ScanDepth::Deep, true, 6, 3, false), search_plans(true, 6));
    }

    #[test]
    fn override_biases_toward_bonus_and_loosens() {
        let kk = k();
        let base = Objective::Balanced.weights();
        // 剩余充裕（>6h）→ 加种放大照常、门控不放宽、deadline=剩余。
        let o = apply_override(&base, 80, 50, 5, &kk, 48 * 3600);
        assert!(o.weights.w_bonus > base.w_bonus);
        assert!(o.strictness < 80 && o.strictness >= 10);
        assert!(o.upload_share <= 25);
        assert!(o.max_add > 5 && o.max_add <= 20, "剩余充裕→加种放大");
        assert!(!o.relax_fit, "限免收尾:门控不放宽");
        assert_eq!(o.deadline_secs, 48 * 3600);
    }

    #[test]
    fn override_tapers_max_add_near_window_end() {
        let kk = k();
        let base = Objective::Balanced.weights();
        // 临近结束（剩余很少）→ 加种放大回落到基准（不再抢下下不完的种）。
        let near = apply_override(&base, 80, 50, 5, &kk, 60);
        assert_eq!(near.max_add, 5, "剩余≈0→放大回落到基准 5");
        assert_eq!(near.deadline_secs, 60);
        // 剩余 3h（半个 taper 参考 6h）→ 放大约在基准与满放大之间。
        let mid = apply_override(&base, 80, 50, 5, &kk, 3 * 3600);
        assert!(mid.max_add >= 5 && mid.max_add < 10, "半程 taper");
    }

    #[test]
    fn override_respects_disabled_quota_extremes() {
        let kk = k();
        let base = Objective::Balanced.weights();
        assert_eq!(apply_override(&base, 80, 0, 5, &kk, 48 * 3600).upload_share, 0);
        assert_eq!(apply_override(&base, 80, 100, 5, &kk, 48 * 3600).upload_share, 100);
    }
}
