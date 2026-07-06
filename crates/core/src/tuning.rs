//! 选种/推荐「预算」调参（运行期可改，无需重新编译）。
//!
//! 这里集中存放过去散落在 `recommend.rs` 与 `relative_admission.rs` 里的**魔法数字**
//! （每轮加种数、体积/窗口/竞争比门槛、动态准入名次/分位/裕度等）。所有默认值 = 历史硬编码值，
//! 行为与之前完全一致。积累足够本地观测数据、离线分析得出更优参数后，
//! **改 `data/config.yaml`（经 `/api/config` 读写）即可生效，无需重编译**。
//!
//! 每个字段都带 `#[serde(default)]`：旧配置缺字段时回退默认、未来加字段也向后兼容。

use serde::{Deserialize, Serialize};

/// 推荐/准入调参。字段按用途分三组：①每轮加种数 ②模板硬约束 ③动态准入。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecommendTuning {
    // ===== ① 每轮加种数（按下行带宽，越严格越少）=====
    /// 每多少 MB/s 下行带宽算一档加种量。默认 3。
    #[serde(default = "d_add_mbs_per_unit")]
    pub add_mbs_per_unit: u32,
    /// 每轮加种数下限。默认 3。
    #[serde(default = "d_add_min")]
    pub add_min: u32,
    /// 每轮加种数上限。默认 12。
    #[serde(default = "d_add_max")]
    pub add_max: u32,
    /// 严格度对加种数的最大削减比例（s=1 时削减此比例）。默认 0.75。
    #[serde(default = "d_add_strictness_cut")]
    pub add_strictness_cut: f64,

    // ===== ② 刷上行模板硬约束 =====
    /// completed（历史完成数=已证明热度）门槛基线。默认 30。
    #[serde(default = "d_up_completed_base")]
    pub up_completed_base: i64,
    /// completed 门槛随严格度的增量（s=1 时加满）。默认 570（→最高 600）。
    #[serde(default = "d_up_completed_span")]
    pub up_completed_span: i64,
    /// 上行类 free 剩余窗口基线（小时）。默认 1。
    #[serde(default = "d_up_free_hours_base")]
    pub up_free_hours_base: i64,
    /// 上行类 free 窗口随严格度增量（小时）。默认 23（→最高 24h）。
    #[serde(default = "d_up_free_hours_span")]
    pub up_free_hours_span: i64,
    /// 上行类体积上限占容量比基线。默认 0.30。
    #[serde(default = "d_up_size_frac_base")]
    pub up_size_frac_base: f64,
    /// 严格度对体积比的削减（s=1 时减此值）。默认 0.25（→最低 0.05）。
    #[serde(default = "d_up_size_frac_cut")]
    pub up_size_frac_cut: f64,
    /// 上行类体积上限下限（GB）。默认 5。
    #[serde(default = "d_up_size_min")]
    pub up_size_min: f64,
    /// 上行类体积上限上限（GB）。默认 200。
    #[serde(default = "d_up_size_max")]
    pub up_size_max: f64,
    /// 竞争比 K 基线：规则 `leechers*K >= seeders`。默认 20。
    #[serde(default = "d_comp_k_base")]
    pub comp_k_base: f64,
    /// 严格度对 K 的削减（越严格越不容忍竞争）。默认 17（→最低 3）。
    #[serde(default = "d_comp_k_cut")]
    pub comp_k_cut: f64,

    // ===== ② 刷魔力模板硬约束 =====
    /// 魔力类 free 窗口基线（小时）。默认 1。
    #[serde(default = "d_bn_free_hours_base")]
    pub bn_free_hours_base: i64,
    /// 魔力类 free 窗口随严格度增量（小时）。默认 23。
    #[serde(default = "d_bn_free_hours_span")]
    pub bn_free_hours_span: i64,
    /// 魔力类体积上限占容量比（不随严格度变）。默认 0.40。
    #[serde(default = "d_bn_size_frac")]
    pub bn_size_frac: f64,
    /// 魔力类体积上限下限（GB）。默认 30。
    #[serde(default = "d_bn_size_min")]
    pub bn_size_min: f64,
    /// 魔力类体积上限上限（GB）。默认 300。
    #[serde(default = "d_bn_size_max")]
    pub bn_size_max: f64,

    // ===== ③ 组合反馈式动态准入 =====
    /// 魔力名次目标基线（满槽时须挤进前 N；m-team 计前 50）。默认 50。
    #[serde(default = "d_bonus_rank_base")]
    pub bonus_rank_base: usize,
    /// 严格度收紧的名次数（s=1 时从基线减去此值）。默认 15（→最严 35）。
    #[serde(default = "d_bonus_rank_cut")]
    pub bonus_rank_cut: usize,
    /// 上行准入分位上限 q∈[0,此值]（越严越高）。默认 0.30。
    #[serde(default = "d_up_quantile_max")]
    pub up_quantile_max: f64,
    /// 准入裕度基线（死区抗抖动）。默认 0.02。
    #[serde(default = "d_margin_base")]
    pub margin_base: f64,
    /// 裕度随严格度增量。默认 0.18（→最严 0.20）。
    #[serde(default = "d_margin_span")]
    pub margin_span: f64,
    /// 持仓样本 < 此值时旁路相对判据（冷启动）。默认 5。
    #[serde(default = "d_min_portfolio")]
    pub min_portfolio: usize,

    // ===== ④ 在途消化视界 =====
    /// 加种字节预算的**消化视界**（小时）：在途未下完总量最多囤「有效速率 × 此时长」的量，
    /// 免费期限更短则取更短者；非免费/无限期免费候选也受此约束。默认 4，夹 [1,48]。
    #[serde(default = "d_inflight_horizon_hours")]
    pub inflight_horizon_hours: f64,
}

impl Default for RecommendTuning {
    fn default() -> Self {
        RecommendTuning {
            add_mbs_per_unit: d_add_mbs_per_unit(),
            add_min: d_add_min(),
            add_max: d_add_max(),
            add_strictness_cut: d_add_strictness_cut(),
            up_completed_base: d_up_completed_base(),
            up_completed_span: d_up_completed_span(),
            up_free_hours_base: d_up_free_hours_base(),
            up_free_hours_span: d_up_free_hours_span(),
            up_size_frac_base: d_up_size_frac_base(),
            up_size_frac_cut: d_up_size_frac_cut(),
            up_size_min: d_up_size_min(),
            up_size_max: d_up_size_max(),
            comp_k_base: d_comp_k_base(),
            comp_k_cut: d_comp_k_cut(),
            bn_free_hours_base: d_bn_free_hours_base(),
            bn_free_hours_span: d_bn_free_hours_span(),
            bn_size_frac: d_bn_size_frac(),
            bn_size_min: d_bn_size_min(),
            bn_size_max: d_bn_size_max(),
            bonus_rank_base: d_bonus_rank_base(),
            bonus_rank_cut: d_bonus_rank_cut(),
            up_quantile_max: d_up_quantile_max(),
            margin_base: d_margin_base(),
            margin_span: d_margin_span(),
            min_portfolio: d_min_portfolio(),
            inflight_horizon_hours: d_inflight_horizon_hours(),
        }
    }
}

impl RecommendTuning {
    /// 把各值夹到安全范围，避免错配置导致越界/反向。使用前调用。
    pub fn clamped(&self) -> RecommendTuning {
        let mut t = self.clone();
        t.add_mbs_per_unit = t.add_mbs_per_unit.max(1);
        t.add_min = t.add_min.clamp(1, 1000);
        t.add_max = t.add_max.clamp(t.add_min, 1000);
        t.add_strictness_cut = t.add_strictness_cut.clamp(0.0, 0.95);
        t.up_completed_base = t.up_completed_base.max(0);
        t.up_completed_span = t.up_completed_span.max(0);
        t.up_free_hours_base = t.up_free_hours_base.max(0);
        t.up_free_hours_span = t.up_free_hours_span.max(0);
        t.up_size_frac_base = t.up_size_frac_base.clamp(0.0, 1.0);
        t.up_size_frac_cut = t.up_size_frac_cut.clamp(0.0, t.up_size_frac_base);
        t.up_size_min = t.up_size_min.max(0.0);
        t.up_size_max = t.up_size_max.max(t.up_size_min);
        t.comp_k_base = t.comp_k_base.max(1.0);
        t.comp_k_cut = t.comp_k_cut.clamp(0.0, t.comp_k_base - 1.0);
        t.bn_free_hours_base = t.bn_free_hours_base.max(0);
        t.bn_free_hours_span = t.bn_free_hours_span.max(0);
        t.bn_size_frac = t.bn_size_frac.clamp(0.0, 1.0);
        t.bn_size_min = t.bn_size_min.max(0.0);
        t.bn_size_max = t.bn_size_max.max(t.bn_size_min);
        t.bonus_rank_base = t.bonus_rank_base.clamp(1, 50);
        t.bonus_rank_cut = t.bonus_rank_cut.min(t.bonus_rank_base - 1);
        t.up_quantile_max = t.up_quantile_max.clamp(0.0, 0.95);
        t.margin_base = t.margin_base.clamp(0.0, 1.0);
        t.margin_span = t.margin_span.clamp(0.0, 1.0);
        t.min_portfolio = t.min_portfolio.max(1);
        t.inflight_horizon_hours = t.inflight_horizon_hours.clamp(1.0, 48.0);
        t
    }
}

// ===== 默认值（= 历史硬编码值）=====
fn d_add_mbs_per_unit() -> u32 {
    3
}
fn d_add_min() -> u32 {
    3
}
fn d_add_max() -> u32 {
    12
}
fn d_add_strictness_cut() -> f64 {
    0.75
}
fn d_up_completed_base() -> i64 {
    30
}
fn d_up_completed_span() -> i64 {
    570
}
fn d_up_free_hours_base() -> i64 {
    1
}
fn d_up_free_hours_span() -> i64 {
    23
}
fn d_up_size_frac_base() -> f64 {
    0.30
}
fn d_up_size_frac_cut() -> f64 {
    0.25
}
fn d_up_size_min() -> f64 {
    5.0
}
fn d_up_size_max() -> f64 {
    200.0
}
fn d_comp_k_base() -> f64 {
    20.0
}
fn d_comp_k_cut() -> f64 {
    17.0
}
fn d_bn_free_hours_base() -> i64 {
    1
}
fn d_bn_free_hours_span() -> i64 {
    23
}
fn d_bn_size_frac() -> f64 {
    0.40
}
fn d_bn_size_min() -> f64 {
    30.0
}
fn d_bn_size_max() -> f64 {
    300.0
}
fn d_bonus_rank_base() -> usize {
    50
}
fn d_bonus_rank_cut() -> usize {
    15
}
fn d_up_quantile_max() -> f64 {
    0.30
}
fn d_margin_base() -> f64 {
    0.02
}
fn d_margin_span() -> f64 {
    0.18
}
fn d_min_portfolio() -> usize {
    5
}
fn d_inflight_horizon_hours() -> f64 {
    4.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_matches_historical_constants() {
        let t = RecommendTuning::default();
        assert_eq!(t.add_mbs_per_unit, 3);
        assert_eq!(t.up_completed_span, 570);
        assert_eq!(t.comp_k_base, 20.0);
        assert_eq!(t.bonus_rank_base, 50);
        assert_eq!(t.min_portfolio, 5);
    }

    #[test]
    fn partial_json_fills_defaults() {
        // 只给一个字段，其余应回退默认。
        let t: RecommendTuning = serde_json::from_str(r#"{"add_max": 20}"#).unwrap();
        assert_eq!(t.add_max, 20);
        assert_eq!(t.add_min, 3); // 默认
        assert_eq!(t.bonus_rank_base, 50); // 默认
    }

    #[test]
    fn clamp_fixes_bad_values() {
        let bad = RecommendTuning {
            add_min: 50,
            add_max: 5, // < min → 应被拉到 min
            up_size_max: 1.0,
            up_size_min: 9.0, // > max → max 应抬到 min
            bonus_rank_base: 80, // > 50 → 夹到 50
            bonus_rank_cut: 999, // → ≤ base-1
            ..Default::default()
        };
        let c = bad.clamped();
        assert!(c.add_max >= c.add_min);
        assert!(c.up_size_max >= c.up_size_min);
        assert_eq!(c.bonus_rank_base, 50);
        assert!(c.bonus_rank_cut <= 49);
    }
}
