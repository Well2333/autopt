//! 养号偏好 → 推荐配置（每站点独立模板）。
//!
//! 依据 `docs/sites/mteam.md`（B 节·做种魔力公式与选种策略）：用户选偏好（魔力/上传/均衡）+ 上传带宽，
//! 结合下载器容量，生成一套**默认准入规则 + 评分(objective/eviction) + 每轮加种数**。
//! 生成的是普通结构化规则，存进账号、可在「高级：自定义规则」里查看/微调。

use autopt_core::rules::{Combine, Condition, Op, Rule, RuleSet};
use autopt_core::scoring::{EvictionGranularity, Objective};
use serde::Serialize;
use serde_json::{json, Value};

/// 一套推荐配置。
#[derive(Debug, Clone, Serialize)]
pub struct Recommendation {
    pub admission_rules: RuleSet,
    pub objective: Objective,
    pub eviction: EvictionGranularity,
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
pub fn recommend(site_kind: &str, objective: Objective, upload_mbs: u32, capacity_gb: f64) -> Recommendation {
    match site_kind {
        _ => mteam(objective, upload_mbs, capacity_gb),
    }
}

/// m-team 模板。`capacity_gb` 为该账号下载器容量上限合计（GB），<=0 时给个保底。
/// `upload_mbs`：上传带宽 MB/s（字节制）。
fn mteam(objective: Objective, upload_mbs: u32, capacity_gb: f64) -> Recommendation {
    let cap = if capacity_gb > 1.0 { capacity_gb } else { 500.0 };
    match objective {
        // 魔力：免费、体积足够大（排除小种）、free 窗口够长、排除最饱和的种；
        // 「冷门/大种/官方」的精细取舍交给评分（MaxBonus 偏好稀缺+大+官方，集中优于分散）。
        Objective::MaxBonus => {
            let max_size = (cap * 0.40).clamp(30.0, 300.0);
            Recommendation {
                admission_rules: RuleSet {
                    rules: vec![rule(
                        "魔力优先：免费、非超大体积",
                        vec![
                            c("is_free", Op::Eq, json!("true")),
                            c("free_remaining_secs", Op::Gt, json!((6 * H).to_string())),
                            c("size_gb", Op::Ge, json!("2")),
                            c("size_gb", Op::Le, json!(fmt(max_size))),
                        ],
                    )],
                },
                objective: Objective::MaxBonus,
                eviction: EvictionGranularity::PreserveLarge,
                max_add_per_cycle: 3,
                note: format!(
                    "魔力优先：免费、体积 2–{:.0}GB、free 剩余>6h（粗筛）；评分在准入池里再挑「大体积·冷门·官方」(集中优于分散)，回收保大删小。",
                    max_size
                ),
            }
        }
        // 上传：免费、有人下载（leechers≥1）、体积按带宽控量；热门细分由评分负责。
        Objective::MaxUpload => {
            let max_size = (cap * 0.15).clamp(10.0, 80.0);
            // 上传带宽越大，每轮可多喂几个跑上传的种子（约每 3 MB/s 一档）。
            let max_add = (upload_mbs / 3).clamp(3, 12);
            Recommendation {
                admission_rules: RuleSet {
                    rules: vec![rule(
                        "上传优先：有人下载的免费种",
                        vec![
                            c("is_free", Op::Eq, json!("true")),
                            c("free_remaining_secs", Op::Gt, json!((6 * H).to_string())),
                            c("leechers", Op::Ge, json!("1")),
                            c("size_gb", Op::Le, json!(fmt(max_size))),
                        ],
                    )],
                },
                objective: Objective::MaxUpload,
                eviction: EvictionGranularity::FewestDeletions,
                max_add_per_cycle: max_add,
                note: format!(
                    "上传优先：免费、有≥1 人下载、体积≤{:.0}GB（按带宽 {} MB/s 控量，每轮加 {} 个）；评分偏好高需求/2xfree(上传翻倍)。",
                    max_size, upload_mbs, max_add
                ),
            }
        }
        // 均衡：免费、适中体积、free 窗口够。
        Objective::Balanced => {
            let max_size = (cap * 0.25).clamp(15.0, 150.0);
            Recommendation {
                admission_rules: RuleSet {
                    rules: vec![rule(
                        "均衡：免费、适中体积",
                        vec![
                            c("is_free", Op::Eq, json!("true")),
                            c("free_remaining_secs", Op::Gt, json!((6 * H).to_string())),
                            c("size_gb", Op::Ge, json!("2")),
                            c("size_gb", Op::Le, json!(fmt(max_size))),
                        ],
                    )],
                },
                objective: Objective::Balanced,
                eviction: EvictionGranularity::PreserveLarge,
                max_add_per_cycle: 5,
                note: format!(
                    "均衡：免费、体积 2–{:.0}GB、free 剩余>6h；上传与魔力并重，由评分挑选。",
                    max_size
                ),
            }
        }
    }
}

fn fmt(x: f64) -> String {
    format!("{:.0}", x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_produce_rules_and_objective() {
        for obj in [Objective::MaxBonus, Objective::MaxUpload, Objective::Balanced] {
            let r = recommend("mteam", obj, 100, 1024.0);
            assert_eq!(r.objective, obj);
            assert_eq!(r.admission_rules.rules.len(), 1);
            assert!(!r.admission_rules.rules[0].conditions.is_empty());
        }
    }

    #[test]
    fn generated_rules_actually_match_a_good_candidate() {
        use serde_json::json;
        // 一个免费、20GB、冷门、free 充足的候选，应被「魔力优先」准入
        let cand = json!({
            "is_free": true, "size_gb": 20.0, "seeders": 5, "leechers": 2,
            "free_remaining_secs": 100_000, "official": false
        });
        let r = recommend("mteam", Objective::MaxBonus, 50, 1024.0);
        assert!(r.admission_rules.evaluate(&cand).matched, "{}", r.admission_rules.evaluate(&cand).reason);
    }

    #[test]
    fn bandwidth_scales_max_add_for_upload() {
        // upload_mbs 为 MB/s（字节制）：12 MB/s→4 个，30 MB/s→10 个（每 3 MB/s 一档）。
        let low = recommend("mteam", Objective::MaxUpload, 12, 500.0).max_add_per_cycle;
        let high = recommend("mteam", Objective::MaxUpload, 30, 500.0).max_add_per_cycle;
        assert!(high > low, "low={low} high={high}");
    }

    #[test]
    fn capacity_scales_size_cap() {
        // 容量越大，魔力模板允许的最大体积越大
        let r_small = recommend("mteam", Objective::MaxBonus, 100, 100.0);
        let r_big = recommend("mteam", Objective::MaxBonus, 100, 2000.0);
        let cap_of = |r: &Recommendation| {
            r.admission_rules.rules[0]
                .conditions
                .iter()
                .find(|c| c.field == "size_gb" && c.op == Op::Le)
                .and_then(|c| c.value.as_str().and_then(|s| s.parse::<f64>().ok()))
                .unwrap()
        };
        assert!(cap_of(&r_big) > cap_of(&r_small));
    }
}
