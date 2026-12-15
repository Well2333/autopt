//! 组合反馈式动态准入（纯逻辑，可单测）。
//!
//! 候选是否值得收，**相对于「当前持仓」**判断，而非固定阈值（用户要求：不再用固定值条件）。
//!
//! 刷魔力：候选基础贡献 `a=time·S·rarity` 须能挤进在管基础池前 `bonus_rank_target` 名
//! （m-team 的 A 对全部完整做种含官方只取前 50）；未满槽→任何正贡献准入。官方种因额外 P 池
//! 无 50 上限而通过预筛，但最终放置仍须用完整 A/P/B 公式比较组合收益。
//! 刷上行：候选**预测口径**上行价值须超过在管种预测价值的 `q` 分位 ×(1+margin)。
//! 冷启动（持仓样本不足）旁路本判据，退回静态模板裁决。
//! 详见 `docs/guidelines/selection-algorithm.md`（历史设计见 `docs/design-history/specs/_archive/2026-06-28-adaptive-templates-and-roi.md`）。

use crate::magic::MagicModel;
use crate::model::ManagedView;
use crate::scoring;
use crate::tuning::RecommendTuning;

/// 持仓派生的准入上下文（每轮扫描从在管视图算一次）。
#[derive(Debug, Clone, Default)]
pub struct Portfolio {
    /// 在管魔力种的基础贡献 `a=time·S·rarity`，**降序**。
    pub base_pool_desc: Vec<f64>,
    /// 占 50 槽但拿不到逐种贡献的非托管同站种数（保守占据池底名额）。
    pub nonmanaged_seeds: usize,
    /// 在管种的预测口径上行价值（`predicted_upload_value`），用于算分位。
    pub up_predicted: Vec<f64>,
}

impl Portfolio {
    /// 从在管视图构造：拍平所有下载器的 ManagedView。
    /// M-Team 基础 A 对当前全部完整做种取前 50，官方种也参与；官方额外 P 池仍独立且无上限。
    /// 与回收侧 `regular_slot_cutoff` 同源，闭合"准入↔回收"环。
    pub fn from_views(views: &[ManagedView], nonmanaged_seeds: usize, m: &MagicModel) -> Self {
        let mut base_pool_desc: Vec<f64> = views
            .iter()
            .filter(|v| v.magic_eligible)
            .map(|v| scoring::base_bonus_contribution(v, m))
            .collect();
        base_pool_desc.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
        // 有意图标签时只与“刷上行”持仓比较；老版本若全无标签则回退全体。
        let has_upload_intent = views.iter().any(|v| v.upload_intent);
        let up_predicted: Vec<f64> = views.iter()
            .filter(|v| !has_upload_intent || v.upload_intent)
            .map(scoring::predicted_upload_value)
            .collect();
        Portfolio { base_pool_desc, nonmanaged_seeds, up_predicted }
    }
}

/// strictness 派生的判据参数。
#[derive(Debug, Clone, Copy)]
pub struct RelParams {
    /// 满槽时候选须挤进的名次（50→35 随严格度收紧）。
    pub bonus_rank_target: usize,
    /// 上行分位 q ∈ [0,0.30]（0=超过最弱，越大越严）。
    pub up_quantile: f64,
    /// 准入裕度：须超过门槛 ×(1+margin)，提供死区抗抖动。
    pub margin: f64,
    /// 持仓样本 < 此值时旁路相对判据（冷启动）。
    pub min_portfolio: usize,
}

impl RelParams {
    /// 由严格度 0–100 + 调参派生。调参默认值 = 历史硬编码值，故默认行为不变。
    pub fn derive(strictness: u8, t: &RecommendTuning) -> Self {
        let s = (strictness.min(100) as f64) / 100.0;
        RelParams {
            bonus_rank_target: t
                .bonus_rank_base
                .saturating_sub((s * t.bonus_rank_cut as f64).round() as usize), // 50..35
            up_quantile: s * t.up_quantile_max,
            margin: t.margin_base + s * t.margin_span,
            min_portfolio: t.min_portfolio,
        }
    }

    /// 用默认调参派生（便于测试/向后兼容）。
    pub fn from_strictness(strictness: u8) -> Self {
        Self::derive(strictness, &RecommendTuning::default())
    }
}

/// 准入裁决（带拒因，便于日志/测试断言）。
#[derive(Debug, Clone, PartialEq)]
pub enum RelAdmit {
    Admit,
    /// 挤不进魔力前 N 名。
    RejectBonusSlot { cand: f64, gate: f64 },
    /// 上行预测价值不达持仓分位。
    RejectUploadWeak { cand: f64, threshold: f64 },
}

impl RelAdmit {
    pub fn admitted(&self) -> bool {
        matches!(self, RelAdmit::Admit)
    }
}

/// 取降序列表在分位 `q∈[0,1]` 处的值（q=0→最弱/末位，q=1→最强/首位）。空列表返回 0。
fn quantile_desc(sorted_desc: &[f64], q: f64) -> f64 {
    if sorted_desc.is_empty() {
        return 0.0;
    }
    let n = sorted_desc.len();
    // 降序：末位是最弱。q=0 取最弱（末位），q=1 取最强（首位）。
    let from_weak = ((1.0 - q.clamp(0.0, 1.0)) * (n as f64 - 1.0)).round() as usize;
    sorted_desc[from_weak.min(n - 1)]
}

/// 魔力预筛：候选基础贡献能否进前 `rank_target`；官方种因额外 P 池直接通过预筛。
pub fn admit_bonus(cand_base: f64, official: bool, p: &Portfolio, rp: &RelParams) -> RelAdmit {
    if official {
        return RelAdmit::Admit; // P 池无 50 上限；组合替换是否增益由完整公式终判
    }
    // 非托管占据池底名额：目标名次内可见的名额数。
    let visible_slots = rp.bonus_rank_target.saturating_sub(p.nonmanaged_seeds);
    if visible_slots == 0 {
        // 基础池已被非托管占满目标名次 → 非官方候选无位可进。
        return RelAdmit::RejectBonusSlot { cand: cand_base, gate: f64::INFINITY };
    }
    if p.base_pool_desc.len() < visible_slots {
        // 仍有空位 → 任何正贡献即准入。
        return if cand_base > 0.0 {
            RelAdmit::Admit
        } else {
            RelAdmit::RejectBonusSlot { cand: cand_base, gate: 0.0 }
        };
    }
    // 已满：须超过目标名次最后一名 ×(1+margin)。
    let gate = p.base_pool_desc[visible_slots - 1] * (1.0 + rp.margin);
    if cand_base > gate {
        RelAdmit::Admit
    } else {
        RelAdmit::RejectBonusSlot { cand: cand_base, gate }
    }
}

/// 上行准入：候选预测价值须超过持仓预测价值的 `q` 分位 ×(1+margin)。
pub fn admit_upload(cand_up: f64, p: &Portfolio, rp: &RelParams) -> RelAdmit {
    if p.up_predicted.len() < rp.min_portfolio {
        return RelAdmit::Admit; // 冷启动旁路
    }
    let mut sorted = p.up_predicted.clone();
    sorted.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let threshold = quantile_desc(&sorted, rp.up_quantile) * (1.0 + rp.margin);
    if cand_up > threshold {
        RelAdmit::Admit
    } else {
        RelAdmit::RejectUploadWeak { cand: cand_up, threshold }
    }
}

/// 总入口：按 kind 分派。`kind_is_bonus`=该候选被归为刷魔力。
pub fn admit(
    cand: &ManagedView,
    kind_is_bonus: bool,
    p: &Portfolio,
    rp: &RelParams,
    m: &MagicModel,
) -> RelAdmit {
    if kind_is_bonus {
        // 魔力侧冷启动：基础池+非托管未占满目标名次时，admit_bonus 自然放行。
        admit_bonus(scoring::base_bonus_contribution(cand, m), cand.official, p, rp)
    } else {
        admit_upload(scoring::predicted_upload_value(cand), p, rp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rp() -> RelParams {
        RelParams { bonus_rank_target: 50, up_quantile: 0.0, margin: 0.05, min_portfolio: 5 }
    }

    #[test]
    fn bonus_unfilled_admits_any_positive() {
        let p = Portfolio { base_pool_desc: vec![100.0, 50.0], nonmanaged_seeds: 0, up_predicted: vec![] };
        assert!(admit_bonus(1.0, false, &p, &rp()).admitted()); // 远未满 50 → 放行
        assert!(!admit_bonus(0.0, false, &p, &rp()).admitted()); // 零贡献不放
    }

    #[test]
    fn bonus_full_requires_beating_gate() {
        // 构造 50 个在管魔力种，第 50 名 base=10。
        let mut base: Vec<f64> = (0..50).map(|i| 10.0 + i as f64).collect();
        base.sort_by(|a, b| b.partial_cmp(a).unwrap());
        let p = Portfolio { base_pool_desc: base, nonmanaged_seeds: 0, up_predicted: vec![] };
        // gate = 第50名(=10) ×1.05 = 10.5。
        assert!(admit_bonus(12.0, false, &p, &rp()).admitted()); // 超过 → 进
        assert!(!admit_bonus(10.2, false, &p, &rp()).admitted()); // 没超过裕度 → 拒
    }

    #[test]
    fn bonus_official_bypasses_slot() {
        let base: Vec<f64> = (0..60).map(|_| 999.0).collect(); // 满且全是高价值
        let p = Portfolio { base_pool_desc: base, nonmanaged_seeds: 0, up_predicted: vec![] };
        assert!(admit_bonus(0.1, true, &p, &rp()).admitted()); // 官方种照进
    }

    #[test]
    fn bonus_nonmanaged_raises_bar() {
        // 49 个可见 + 30 非托管 → 目标名次 50 内可见名额 = 20，已满（49≥20）→ 看第20名。
        let mut base: Vec<f64> = (0..49).map(|i| 1.0 + i as f64).collect();
        base.sort_by(|a, b| b.partial_cmp(a).unwrap());
        let p = Portfolio { base_pool_desc: base.clone(), nonmanaged_seeds: 30, up_predicted: vec![] };
        let gate = base[19] * 1.05; // 第20名
        assert!(admit_bonus(gate + 1.0, false, &p, &rp()).admitted());
        assert!(!admit_bonus(gate - 1.0, false, &p, &rp()).admitted());
    }

    #[test]
    fn bonus_nonmanaged_fills_target_rejects() {
        // 非托管 ≥ 目标名次 → 无可见位。
        let p = Portfolio { base_pool_desc: vec![5.0], nonmanaged_seeds: 50, up_predicted: vec![] };
        assert!(!admit_bonus(1e9, false, &p, &rp()).admitted());
    }

    #[test]
    fn upload_beats_weakest_at_q0() {
        let p = Portfolio { base_pool_desc: vec![], nonmanaged_seeds: 0,
            up_predicted: vec![0.05, 0.12, 0.31, 0.58, 0.72] };
        // q=0 → 门槛=最弱 0.05 ×1.05=0.0525。
        assert!(admit_upload(0.20, &p, &rp()).admitted());
        assert!(!admit_upload(0.04, &p, &rp()).admitted());
    }

    #[test]
    fn upload_quantile_raises_threshold() {
        let p = Portfolio { base_pool_desc: vec![], nonmanaged_seeds: 0,
            up_predicted: vec![0.05, 0.12, 0.31, 0.58, 0.72] };
        let strict = RelParams { up_quantile: 0.25, margin: 0.05, bonus_rank_target: 50, min_portfolio: 5 };
        // q=0.25 在 5 个里取 from_weak = round(0.75*4)=3 → 降序[0.72,0.58,0.31,0.12,0.05][3]=0.12。
        assert!(!admit_upload(0.10, &p, &strict).admitted()); // 0.10 < 0.12×1.05
        assert!(admit_upload(0.20, &p, &strict).admitted());
    }

    #[test]
    fn upload_cold_start_bypasses() {
        let p = Portfolio { base_pool_desc: vec![], nonmanaged_seeds: 0, up_predicted: vec![0.01, 0.02] };
        assert!(admit_upload(0.001, &p, &rp()).admitted()); // < min_portfolio → 旁路放行
    }

    #[test]
    fn strictness_params_monotone() {
        let loose = RelParams::from_strictness(0);
        let strict = RelParams::from_strictness(100);
        assert_eq!(loose.bonus_rank_target, 50);
        assert_eq!(strict.bonus_rank_target, 35);
        assert!(strict.up_quantile > loose.up_quantile);
        assert!(strict.margin > loose.margin);
    }
}
