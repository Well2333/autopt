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
/// `upload_mbs`：上传带宽（MB/s，字节制，与 qBit KiB/s 对齐；非 Mbps 比特）。
pub fn recommend(site_kind: &str, upload_mbs: u32, capacity_gb: f64) -> Recommendation {
    // 目前仅 m-team；未知站点也回退 m-team 模板。
    let _ = site_kind;
    mteam(upload_mbs, capacity_gb)
}

/// m-team 双模板。`capacity_gb` 为该账号下载器容量上限合计（GB），<=0 时给个保底。
fn mteam(upload_mbs: u32, capacity_gb: f64) -> Recommendation {
    let cap = if capacity_gb > 1.0 { capacity_gb } else { 500.0 };

    // 刷上行：免费、有人下载(leechers≥1)、体积按带宽控量；热门细分由评分负责。
    let up_size = (cap * 0.15).clamp(10.0, 80.0);
    let upload_rules = RuleSet {
        rules: vec![rule(
            "刷上行：有人下载的免费种",
            vec![
                c("is_free", Op::Eq, json!("true")),
                c("free_remaining_secs", Op::Gt, json!((6 * H).to_string())),
                c("leechers", Op::Ge, json!("1")),
                c("size_gb", Op::Le, json!(fmt(up_size))),
            ],
        )],
    };

    // 刷魔力：免费、体积足够大(排除小种)、非超大、free 窗口够；冷门/大种/官方由评分挑。
    let bn_size = (cap * 0.40).clamp(30.0, 300.0);
    let bonus_rules = RuleSet {
        rules: vec![rule(
            "刷魔力：免费、非超大体积",
            vec![
                c("is_free", Op::Eq, json!("true")),
                c("free_remaining_secs", Op::Gt, json!((6 * H).to_string())),
                c("size_gb", Op::Ge, json!("2")),
                c("size_gb", Op::Le, json!(fmt(bn_size))),
            ],
        )],
    };

    // 上传带宽越大，每轮可多喂几个种子（约每 3 MB/s 一档）。
    let max_add = (upload_mbs / 3).clamp(3, 12);
    Recommendation {
        upload_rules,
        bonus_rules,
        max_add_per_cycle: max_add,
        note: format!(
            "已生成两套规则：刷上行(免费·有≥1人下载·体积≤{:.0}GB)、刷魔力(免费·体积2–{:.0}GB)；\
             每轮最多加 {} 个（按带宽 {} MB/s）。用「配额滑动条」决定两类各占多少，评分各按其目标挑选。",
            up_size, bn_size, max_add, upload_mbs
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
        let r = recommend("mteam", 100, 1024.0);
        assert_eq!(r.upload_rules.rules.len(), 1);
        assert_eq!(r.bonus_rules.rules.len(), 1);
        assert!(!r.upload_rules.rules[0].conditions.is_empty());
        assert!(!r.bonus_rules.rules[0].conditions.is_empty());
    }

    #[test]
    fn upload_rule_matches_demand_free_torrent() {
        let cand = json!({
            "is_free": true, "size_gb": 20.0, "seeders": 5, "leechers": 8,
            "free_remaining_secs": 100_000, "official": false
        });
        let r = recommend("mteam", 50, 1024.0);
        assert!(r.upload_rules.evaluate(&cand).matched, "{}", r.upload_rules.evaluate(&cand).reason);
        assert!(r.bonus_rules.evaluate(&cand).matched, "{}", r.bonus_rules.evaluate(&cand).reason);
    }

    #[test]
    fn bandwidth_scales_max_add() {
        let low = recommend("mteam", 12, 500.0).max_add_per_cycle;
        let high = recommend("mteam", 30, 500.0).max_add_per_cycle;
        assert!(high > low, "low={low} high={high}");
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
        let r_small = recommend("mteam", 100, 100.0);
        let r_big = recommend("mteam", 100, 2000.0);
        assert!(cap_of(&r_big) > cap_of(&r_small));
    }
}
