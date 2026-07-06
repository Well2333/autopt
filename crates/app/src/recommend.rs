//! 推荐配置：一次生成「刷上行」+「刷魔力」两套准入规则模板（每站点独立）。
//!
//! 依据 `docs/sites/mteam/README.md`（B 节·做种魔力公式与选种策略）。上行类偏向「有人下载的免费种、
//! 体积按带宽控量」；魔力类偏向「大体积、非超大、free 充足」（冷门/官方的精细取舍交给评分）。
//! 生成的是普通结构化规则，存进账号 `upload_rules`/`bonus_rules`，可在「高级」里查看/微调。

use autopt_core::rules::{Combine, Condition, Op, Rule, RuleSet};
use autopt_core::tuning::RecommendTuning;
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
/// `t`：推荐「预算」调参（默认值 = 历史硬编码值；运行期可经配置调整、无需重编译）。
pub fn recommend(
    site_kind: &str,
    download_mbs: u32,
    capacity_gb: f64,
    strictness: u8,
    t: &RecommendTuning,
) -> Recommendation {
    // 目前仅 m-team；未知站点也回退 m-team 模板。
    let _ = site_kind;
    mteam(download_mbs, capacity_gb, strictness, t)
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
fn mteam(download_mbs: u32, capacity_gb: f64, strictness: u8, t: &RecommendTuning) -> Recommendation {
    let cap = if capacity_gb > 1.0 { capacity_gb } else { 500.0 };
    let s = (strictness.min(100) as f64) / 100.0; // 0..1，越大越严格

    // 模板只保留**绝对硬约束**（is_free / free 窗口 / 体积上限=带宽空间物理上限 / completed=已证明热度 /
    // leechers≥1=非零需求 / 竞争不过分）；「需求多少、体积多大、多冷门」这类**相对好坏**改由
    // orchestrator 的「组合反馈式动态准入」按当前持仓判定（不再用固定值阈值）。
    // 所有阈值改读 `RecommendTuning`（默认值 = 历史硬编码值），积累数据后可经配置调参。
    let up_completed = t.up_completed_base + (s * t.up_completed_span as f64).round() as i64; // 30..600
    let up_free_h = t.up_free_hours_base + (s * t.up_free_hours_span as f64).round() as i64; // 1..24h
    let up_size =
        (cap * (t.up_size_frac_base - s * t.up_size_frac_cut)).clamp(t.up_size_min, t.up_size_max);
    // 竞争比（rhai，整数乘法规避 int×float）：seeders ≤ leechers×K，越严格 K 越小（更不容忍竞争）。
    let comp_k = (t.comp_k_base - s * t.comp_k_cut).round() as i64; // 20..3
    let upload_free = || {
        vec![
            c("is_free", Op::Eq, json!("true")),
            c("free_remaining_secs", Op::Gt, json!((up_free_h * H).to_string())),
            c("size_gb", Op::Le, json!(fmt(up_size))),
        ]
    };
    // A：当前有人下（leechers≥1）+ 竞争不过分（rhai）。
    let mut rule_a_conds = upload_free();
    rule_a_conds.push(c("leechers", Op::Ge, json!("1")));
    let rule_a = Rule {
        name: "刷上行：当前有人下载".into(),
        conditions: rule_a_conds,
        combine: Combine::And,
        rhai: Some(format!("leechers * {comp_k} >= seeders")),
        enabled: true,
    };
    // B：已证明热门（completed≥C，绝对信号；不加竞争比——可能此刻 leechers 少）。
    let mut rule_b_conds = upload_free();
    rule_b_conds.push(c("completed", Op::Ge, json!(up_completed.to_string())));
    let upload_rules = RuleSet {
        rules: vec![rule_a, rule("刷上行：已证明热门", rule_b_conds)],
    };

    // 刷魔力：体积下限/稀有度上限**改由动态准入（挤进基础池前 50）承担**——大+冷门自然 a=S·rarity 高。
    // 两条规则（任一命中即准入）：
    //  ① 免费种：免费 + free 窗口足够 + 非超大体积 —— 下载零成本，捡便宜魔力。
    //  ② **官方种**：官方(MTeam/MWeb) + 非超大体积，**不要求免费** —— 官方魔力无 50 上限、体积超线性、
    //     一次下载永久产魔力，即便非免费也值得抓（修复：此前 is_free 硬门把非免费官种/成人区官种全挡掉）。
    let bn_free_h = t.bn_free_hours_base + (s * t.bn_free_hours_span as f64).round() as i64; // 1..24h
    let bn_size = (cap * t.bn_size_frac).clamp(t.bn_size_min, t.bn_size_max);
    let bonus_rules = RuleSet {
        rules: vec![
            rule(
                "刷魔力·免费种",
                vec![
                    c("is_free", Op::Eq, json!("true")),
                    c("free_remaining_secs", Op::Gt, json!((bn_free_h * H).to_string())),
                    c("size_gb", Op::Le, json!(fmt(bn_size))),
                ],
            ),
            rule(
                "刷魔力·官方种(无 50 上限·可非免费)",
                vec![
                    c("official", Op::Eq, json!("true")),
                    c("size_gb", Op::Le, json!(fmt(bn_size))),
                ],
            ),
        ],
    };

    // 下行带宽越大每轮可多下几个（每 3 MB/s 一档）；越严格越少（最多降到 1/4）。
    // 加种=要下载，受下行约束；上行带宽不影响加几个（上行饱和另有独立门控）。
    let base_add = (download_mbs / t.add_mbs_per_unit).clamp(t.add_min, t.add_max);
    let max_add = ((base_add as f64) * (1.0 - t.add_strictness_cut * s)).round().max(1.0) as u32;
    Recommendation {
        upload_rules,
        bonus_rules,
        max_add_per_cycle: max_add,
        note: format!(
            "已生成规则（严格度「{}」{:.0}%）：刷上行(免费·有人下且竞争≤{}×·或历史完成≥{}·体积≤{:.0}GB)、\
             刷魔力(免费种 或 <b>官方种(MTeam/MWeb，无 50 上限·可非免费)</b>·体积≤{:.0}GB)；每轮最多加 {} 个（按下行带宽 {} MB/s）。\
             「需求多少/体积多大/多冷门」由<b>组合反馈式动态准入</b>按当前持仓实时判定（不再用固定阈值）：\
             魔力候选须能挤进做种前 50（官方种破例·独立无上限）、上行候选须优于现有最弱上行种。越严格→相对持仓要求越高、每轮越少。",
            strictness_label(s), s * 100.0, comp_k, up_completed, up_size, bn_size, max_add, download_mbs
        ),
    }
}

fn fmt(x: f64) -> String {
    format!("{:.0}", x)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试统一用默认调参。
    fn rec(site: &str, dl: u32, cap: f64, strict: u8) -> Recommendation {
        recommend(site, dl, cap, strict, &RecommendTuning::default())
    }

    #[test]
    fn produces_both_rule_sets() {
        let r = rec("mteam", 100, 1024.0, 50);
        // 刷上行两条：当前有人下 / 已证明热门（任一命中即准入）。
        assert_eq!(r.upload_rules.rules.len(), 2);
        // 刷魔力两条：免费种 / 官方种(可非免费)。
        assert_eq!(r.bonus_rules.rules.len(), 2);
        assert!(!r.upload_rules.rules[0].conditions.is_empty());
        assert!(!r.bonus_rules.rules[0].conditions.is_empty());
        // 已证明热门规则用 completed 门槛。
        assert!(r.upload_rules.rules[1].conditions.iter().any(|c| c.field == "completed"));
        // 「当前有人下」规则带竞争比 rhai；魔力规则不再含固定 seeders/size 下限（交动态准入）。
        assert!(r.upload_rules.rules[0].rhai.as_deref().unwrap_or("").contains("seeders"));
        assert!(!r.bonus_rules.rules[0].conditions.iter().any(|c| c.field == "seeders"));
    }

    #[test]
    fn proven_hot_torrent_admitted_even_with_few_leechers() {
        // 此刻 leechers 少，但历史完成数高 → 仍应被「已证明热门」规则准入。
        let cand = json!({
            "is_free": true, "size_gb": 15.0, "seeders": 8, "leechers": 0,
            "completed": 5000, "free_remaining_secs": 100_000, "official": false
        });
        let r = rec("mteam", 50, 1024.0, 50);
        assert!(r.upload_rules.evaluate(&cand).matched, "{}", r.upload_rules.evaluate(&cand).reason);
    }

    #[test]
    fn upload_rule_matches_demand_free_torrent() {
        let cand = json!({
            "is_free": true, "size_gb": 20.0, "seeders": 5, "leechers": 8,
            "free_remaining_secs": 100_000, "official": false
        });
        // 用宽松档(0)确保 leechers=8、size=20 的常规种命中两套规则。
        let r = rec("mteam", 50, 1024.0, 0);
        assert!(r.upload_rules.evaluate(&cand).matched, "{}", r.upload_rules.evaluate(&cand).reason);
        assert!(r.bonus_rules.evaluate(&cand).matched, "{}", r.bonus_rules.evaluate(&cand).reason);
    }

    #[test]
    fn official_non_free_admitted_but_plain_non_free_not() {
        let r = rec("mteam", 50, 1024.0, 50);
        // 官方种、非免费(PERCENT_50→is_free=false)、体积适中 → 应被「官方种」规则准入（修复官种漏选）。
        let official_nonfree = json!({
            "is_free": false, "official": true, "size_gb": 20.0, "seeders": 3, "leechers": 0,
            "free_remaining_secs": 0
        });
        assert!(r.bonus_rules.evaluate(&official_nonfree).matched, "非免费官方种应准入魔力");
        // 普通种、非免费 → 两条魔力规则都不该命中（不浪费下载量抢非免费非官方种）。
        let plain_nonfree = json!({
            "is_free": false, "official": false, "size_gb": 20.0, "seeders": 3, "leechers": 0,
            "free_remaining_secs": 0
        });
        assert!(!r.bonus_rules.evaluate(&plain_nonfree).matched, "非免费普通种不应准入魔力");
    }

    #[test]
    fn bandwidth_scales_max_add() {
        let low = rec("mteam", 12, 500.0, 50).max_add_per_cycle;
        let high = rec("mteam", 30, 500.0, 50).max_add_per_cycle;
        assert!(high > low, "low={low} high={high}");
    }

    #[test]
    fn strictness_tightens_and_reduces() {
        let loose = rec("mteam", 30, 1000.0, 0);
        let strict = rec("mteam", 30, 1000.0, 100);
        // 严格 → 每轮加种更少。
        assert!(strict.max_add_per_cycle < loose.max_add_per_cycle);
        // 严格 → 「已证明热门」的 completed 门槛更高（leechers 已改固定下限 1，相对好坏交动态准入）。
        let completed_of = |r: &Recommendation| {
            r.upload_rules.rules[1]
                .conditions
                .iter()
                .find(|c| c.field == "completed")
                .and_then(|c| c.value.as_str().and_then(|s| s.parse::<i64>().ok()))
                .unwrap()
        };
        assert!(completed_of(&strict) > completed_of(&loose), "strict completed 应更高");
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
        let r_small = rec("mteam", 100, 100.0, 50);
        let r_big = rec("mteam", 100, 2000.0, 50);
        assert!(cap_of(&r_big) > cap_of(&r_small));
    }
}
