//! 推荐配置：一次生成「刷上行」+「刷魔力」两套准入规则模板（每站点独立）。
//!
//! 依据 `docs/sites/mteam.md`（B 节·做种魔力公式与选种策略）。上行类偏向「有人下载的免费种、
//! 体积按带宽控量」；魔力类偏向「大体积、非超大、free 充足」（冷门/官方的精细取舍交给评分）。
//! 生成的是普通结构化规则，存进账号 `upload_rules`/`bonus_rules`，可在「高级」里查看/微调。

use autopt_core::rules::{Combine, Condition, Op, Rule, RuleSet};
use serde::Serialize;
use serde_json::{json, Value};

/// 一套推荐配置（两类规则 + 每轮加种数 + 说明）。
#[derive(Debug, Clone, Serialize)]
pub struct Recommendation {
    pub upload_rules: RuleSet,
    pub bonus_rules: RuleSet,
    pub max_add_per_cycle: u32,
    /// 给 UI 展示的人类可读说明。
    pub note: String,
}

fn c(field: &str, op: Op, value: Value) -> Condition {
    Condition { field: field.into(), op, value }
}
fn rule(name: &str, conds: Vec<Condition>) -> Rule {
    Rule { name: name.into(), conditions: conds, combine: Combine::And, rhai: None, enabled: true }
}
const H: i64 = 3600;

/// 入口：按站点类型分派（目前 m-team；未知站点回退 m-team 模板）。
/// `download_mbs`：下载带宽（MB/s，字节制，与 qBit KiB/s 对齐；非 Mbps 比特）。
///   决定「每轮加种数」——加种=要把种子下载下来，受下行带宽约束；上行带宽不影响加几个
///   （上行饱和另有独立门控，见 orchestrator）。
/// `strictness`：筛选严格度 0–100（0=宽松/数量多·质量散，100=严格/质量高·数量少）。
pub fn recommend(site_kind: &str, download_mbs: u32, capacity_gb: f64, strictness: u8) -> Recommendation {
    // 目前仅 m-team；未知站点也回退 m-team 模板。
    let _ = site_kind;
    mteam(download_mbs, capacity_gb, strictness)
}

/// 严格度档位描述（仅用于说明文案）。
fn strictness_label(s: f64) -> &'static str {
    match (s * 100.0).round() as i64 {
        0..=20 => "宽松",
        21..=40 => "较宽松",
        41..=60 => "均衡",
        61..=80 => "较严格",
        _ => "严格",
    }
}

/// m-team 双模板。`capacity_gb` 为该账号下载器容量上限合计（GB），<=0 时给个保底。
/// `download_mbs` 为下行带宽（决定每轮加种数）。
/// `strictness` 0–100：越严格，门槛越高（需求人数更多、free 窗口更长、体积带更窄、每轮更少）。
fn mteam(download_mbs: u32, capacity_gb: f64, strictness: u8) -> Recommendation {
    let cap = if capacity_gb > 1.0 { capacity_gb } else { 500.0 };
    let s = (strictness.min(100) as f64) / 100.0; // 0..1，越大越严格

    // 刷上行：越严格→要求需求更多、free 窗口更长、体积更收紧（高需求快周转）。
    // 需求用「当前 leechers」或「已证明热门 timesCompleted」二者之一（任一命中即准入）——
    // 抓住"此刻 leechers 少但历史很热"的种子（实机研究：timesCompleted 是更稳的需求信号）。
    let up_leechers = 1 + (s * 11.0).round() as i64; // 1..12（严格=很热门）
    let up_completed = 50 + (s * 1950.0).round() as i64; // 50..2000（严格=要更"被证明"过）
    let up_free_h = 1 + (s * 23.0).round() as i64; // 1..24h（严格=刚放免费、剩余久）
    let up_size = (cap * (0.30 - s * 0.27)).clamp(4.0, 200.0); // 严格→更小：~cap*0.30→cap*0.03
    let upload_base = |demand: Condition| {
        vec![
            c("is_free", Op::Eq, json!("true")),
            c("free_remaining_secs", Op::Gt, json!((up_free_h * H).to_string())),
            demand,
            c("size_gb", Op::Le, json!(fmt(up_size))),
        ]
    };
    let upload_rules = RuleSet {
        rules: vec![
            rule("刷上行：当前有人下载的免费种", upload_base(c("leechers", Op::Ge, json!(up_leechers.to_string())))),
            rule("刷上行：已证明热门的免费种", upload_base(c("completed", Op::Ge, json!(up_completed.to_string())))),
        ],
    };

    // 刷魔力：魔力∝体积×稀有度×msUp×官方（仅前 50 计入）→ 偏好**大 + 冷门**。
    // 越严格→体积下限更大、做种数上限更低（更稀有）、free 窗口更长。
    let bn_min = 1.0 + s * 29.0; // 1..30 GB（严格=只要大种）
    let bn_seeders = (50.0 - s * 45.0).round() as i64; // 50..5（严格=要更冷门=魔力倍率更高）
    let bn_free_h = 1 + (s * 23.0).round() as i64; // 1..24h
    let bn_size = (cap * 0.40).clamp(30.0, 300.0);
    let bonus_rules = RuleSet {
        rules: vec![rule(
            "刷魔力：免费、大体积、冷门",
            vec![
                c("is_free", Op::Eq, json!("true")),
                c("free_remaining_secs", Op::Gt, json!((bn_free_h * H).to_string())),
                c("size_gb", Op::Ge, json!(fmt(bn_min))),
                c("size_gb", Op::Le, json!(fmt(bn_size))),
                c("seeders", Op::Le, json!(bn_seeders.to_string())),
            ],
        )],
    };

    // 下行带宽越大每轮可多下几个（每 3 MB/s 一档）；越严格越少（最多降到 1/4）。
    // 加种=要下载，受下行约束；上行带宽不影响加几个（上行饱和另有独立门控）。
    let base_add = (download_mbs / 3).clamp(3, 12);
    let max_add = ((base_add as f64) * (1.0 - 0.75 * s)).round().max(1.0) as u32;
    Recommendation {
        upload_rules,
        bonus_rules,
        max_add_per_cycle: max_add,
        note: format!(
            "已生成两套规则（严格度「{}」{:.0}%）：刷上行(免费·下载≥{}人 或 历史完成≥{}·体积≤{:.0}GB)、\
             刷魔力(免费·体积{:.0}–{:.0}GB·做种≤{}=冷门)；每轮最多加 {} 个（按下行带宽 {} MB/s）。\
             越严格→质量更高但数量更少。用「配额滑动条」决定两类各占多少。",
            strictness_label(s), s * 100.0, up_leechers, up_completed, up_size, bn_min, bn_size,
            bn_seeders, max_add, download_mbs
        ),
    }
}

fn fmt(x: f64) -> String {
    format!("{:.0}", x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn produces_both_rule_sets() {
        let r = recommend("mteam", 100, 1024.0, 50);
        // 刷上行两条：当前有人下 / 已证明热门（任一命中即准入）。
        assert_eq!(r.upload_rules.rules.len(), 2);
        assert_eq!(r.bonus_rules.rules.len(), 1);
        assert!(!r.upload_rules.rules[0].conditions.is_empty());
        assert!(!r.bonus_rules.rules[0].conditions.is_empty());
        // 已证明热门规则用 completed 门槛。
        assert!(r.upload_rules.rules[1].conditions.iter().any(|c| c.field == "completed"));
        // 魔力规则含稀有度（做种数上限）。
        assert!(r.bonus_rules.rules[0].conditions.iter().any(|c| c.field == "seeders"));
    }

    #[test]
    fn proven_hot_torrent_admitted_even_with_few_leechers() {
        // 此刻 leechers 少，但历史完成数高 → 仍应被「已证明热门」规则准入。
        let cand = json!({
            "is_free": true, "size_gb": 15.0, "seeders": 8, "leechers": 0,
            "completed": 5000, "free_remaining_secs": 100_000, "official": false
        });
        let r = recommend("mteam", 50, 1024.0, 50);
        assert!(r.upload_rules.evaluate(&cand).matched, "{}", r.upload_rules.evaluate(&cand).reason);
    }

    #[test]
    fn upload_rule_matches_demand_free_torrent() {
        let cand = json!({
            "is_free": true, "size_gb": 20.0, "seeders": 5, "leechers": 8,
            "free_remaining_secs": 100_000, "official": false
        });
        // 用宽松档(0)确保 leechers=8、size=20 的常规种命中两套规则。
        let r = recommend("mteam", 50, 1024.0, 0);
        assert!(r.upload_rules.evaluate(&cand).matched, "{}", r.upload_rules.evaluate(&cand).reason);
        assert!(r.bonus_rules.evaluate(&cand).matched, "{}", r.bonus_rules.evaluate(&cand).reason);
    }

    #[test]
    fn bandwidth_scales_max_add() {
        let low = recommend("mteam", 12, 500.0, 50).max_add_per_cycle;
        let high = recommend("mteam", 30, 500.0, 50).max_add_per_cycle;
        assert!(high > low, "low={low} high={high}");
    }

    #[test]
    fn strictness_tightens_and_reduces() {
        let loose = recommend("mteam", 30, 1000.0, 0);
        let strict = recommend("mteam", 30, 1000.0, 100);
        // 严格 → 每轮加种更少。
        assert!(strict.max_add_per_cycle < loose.max_add_per_cycle);
        // 严格 → 刷上行要求的 leechers 下限更高。
        let leech_of = |r: &Recommendation| {
            r.upload_rules.rules[0]
                .conditions
                .iter()
                .find(|c| c.field == "leechers")
                .and_then(|c| c.value.as_str().and_then(|s| s.parse::<i64>().ok()))
                .unwrap()
        };
        assert!(leech_of(&strict) > leech_of(&loose), "strict应更高");
    }

    #[test]
    fn capacity_scales_bonus_size_cap() {
        let cap_of = |r: &Recommendation| {
            r.bonus_rules.rules[0]
                .conditions
                .iter()
                .find(|c| c.field == "size_gb" && c.op == Op::Le)
                .and_then(|c| c.value.as_str().and_then(|s| s.parse::<f64>().ok()))
                .unwrap()
        };
        let r_small = recommend("mteam", 100, 100.0, 50);
        let r_big = recommend("mteam", 100, 2000.0, 50);
        assert!(cap_of(&r_big) > cap_of(&r_small));
    }
}
