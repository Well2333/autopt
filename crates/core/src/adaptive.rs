//! 养号偏好的「浮动自适应」策略（纯逻辑，可单测；CLAUDE.md §8）。
//!
//! 用单一**成熟度标量 κ ∈ [0,1]** 随运行信号平滑驱动三件事：价值权重（上行↔魔力）、
//! 准入严格度、上行/魔力配额。κ≈0（冷启动/上行没跑满）→ 放宽收种 + 优先上传速度；
//! κ≈1（上行稳定跑满 / 养够时长）→ 收紧筛选 + 偏好做种魔力。全程连续插值、无相位跳变。
//!
//! 设计要点（来自多智能体研究 + 红队风险评审）：
//! - 主信号 = 上行链路利用率（平滑 EMA / 饱和阈），辅以做种槽位填充、最久做种时长；
//! - κ 自身再做一层 EMA 平滑（`kappa_ema_alpha`）抗抖动，避免「加种↔换出」极限环；
//! - 有效严格度只在 `[strictness_min, 用户值]` 内浮动（冷启动放宽，不超过用户上限）。

use serde::{Deserialize, Serialize};

use crate::scoring::{self, Objective, ScoringWeights};

/// 自适应常量（serde 默认 = 出厂值，可经 config 覆盖；默认即合理行为）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AdaptiveConsts {
    /// 是否启用浮动自适应（关 → 调用方退回静态预设）。
    #[serde(default = "d_enabled")]
    pub enabled: bool,
    /// 成熟所需「最久做种时长」(秒)，默认 7 天。
    #[serde(default = "d_t_mature")]
    pub t_mature_secs: i64,
    /// 慢通道（做种时长+槽位填充）对 κ 的封顶占比，默认 0.7：
    /// 即便上行从不饱和，养够也只漂到 0.7，留 0.3 给「真把上行跑满」。
    #[serde(default = "d_blend")]
    pub maturity_blend: f64,
    /// 冷启动严格度下限系数 `G_MIN`，默认 0.2（κ=0 时有效严格度 = 用户值 ×0.2）。
    #[serde(default = "d_strict_floor")]
    pub strict_floor: f64,
    /// 冷启动上行配额占比，默认 0.85（85% 名额给刷上行）。
    #[serde(default = "d_share_cold")]
    pub share_cold: f64,
    /// 成熟期上行配额占比，默认 0.35（65% 名额转向刷魔力）。
    #[serde(default = "d_share_mature")]
    pub share_mature: f64,
    /// κ 每轮向新 raw 值移动的比例（EMA 平滑），默认 0.3 → 约 3 轮响应。
    #[serde(default = "d_kappa_alpha")]
    pub kappa_ema_alpha: f64,
    /// 有效严格度下限，默认 15（永不把准入完全放空）。
    #[serde(default = "d_strict_min")]
    pub strictness_min: u8,
}

fn d_enabled() -> bool { true }
fn d_t_mature() -> i64 { 604_800 }
fn d_blend() -> f64 { 0.7 }
fn d_strict_floor() -> f64 { 0.2 }
fn d_share_cold() -> f64 { 0.85 }
fn d_share_mature() -> f64 { 0.35 }
fn d_kappa_alpha() -> f64 { 0.3 }
fn d_strict_min() -> u8 { 15 }

impl Default for AdaptiveConsts {
    fn default() -> Self {
        AdaptiveConsts {
            enabled: d_enabled(),
            t_mature_secs: d_t_mature(),
            maturity_blend: d_blend(),
            strict_floor: d_strict_floor(),
            share_cold: d_share_cold(),
            share_mature: d_share_mature(),
            kappa_ema_alpha: d_kappa_alpha(),
            strictness_min: d_strict_min(),
        }
    }
}

impl AdaptiveConsts {
    /// 夹紧到安全范围，避免坏配置导致异常。
    pub fn clamped(&self) -> Self {
        AdaptiveConsts {
            enabled: self.enabled,
            t_mature_secs: self.t_mature_secs.max(3600),
            maturity_blend: self.maturity_blend.clamp(0.0, 1.0),
            strict_floor: self.strict_floor.clamp(0.0, 1.0),
            share_cold: self.share_cold.clamp(0.0, 1.0),
            share_mature: self.share_mature.clamp(0.0, 1.0),
            kappa_ema_alpha: self.kappa_ema_alpha.clamp(0.05, 1.0),
            strictness_min: self.strictness_min.min(100),
        }
    }
}

/// 驱动自适应的运行信号（每轮扫描采集）。
#[derive(Debug, Clone, Copy)]
pub struct MaturitySignals {
    /// 上行利用率 = 平滑上行 / 限速 / 饱和阈；`None`=无任何已知限速（退回慢通道）。
    pub up_util: Option<f64>,
    /// 在管种里最久的做种时长(秒)，作为「该下载器养了多久」的代理。
    pub oldest_seed_secs: i64,
    /// 同站做种总数（托管+非托管）。
    pub total_seeds: usize,
    /// 做种魔力上限（m-team=50）。
    pub seed_cap: usize,
}

/// 本轮生效的策略（喂给既有 scoring / RelParams / 配额逻辑）。
#[derive(Debug, Clone, Copy)]
pub struct EffectiveStrategy {
    pub kappa: f64,
    pub weights: ScoringWeights,
    pub strictness: u8,
    pub upload_share: u8,
}

#[inline]
fn clampf(x: f64, a: f64, b: f64) -> f64 {
    x.max(a).min(b)
}

/// 由信号算「原始」κ（未平滑）。
pub fn raw_kappa(sig: &MaturitySignals, k: &AdaptiveConsts) -> f64 {
    let util = sig.up_util.map(|u| clampf(u, 0.0, 1.0)).unwrap_or(0.0);
    let fill = if sig.seed_cap > 0 {
        clampf(sig.total_seeds as f64 / sig.seed_cap as f64, 0.0, 1.0)
    } else {
        0.0
    };
    let age = clampf(sig.oldest_seed_secs as f64 / k.t_mature_secs.max(1) as f64, 0.0, 1.0);
    let maturity = 0.5 * age + 0.5 * fill;
    // 上行利用率为主导（真把管子跑满才算成熟）；养够时长/填满槽位只作慢通道下限。
    clampf(util.max(k.maturity_blend * maturity), 0.0, 1.0)
}

/// κ 的 EMA 平滑（无历史则取原始值）。
pub fn smooth_kappa(prev: Option<f64>, raw: f64, alpha: f64) -> f64 {
    let a = alpha.clamp(0.0, 1.0);
    match prev {
        Some(p) => clampf(p + a * (raw - p), 0.0, 1.0),
        None => clampf(raw, 0.0, 1.0),
    }
}

/// 计算本轮生效策略。`prev_kappa`=该账号上轮平滑后的 κ（用于 EMA 抗抖）。
/// `user_strictness`/`user_share` = 用户在 WebUI 设的目标值（成熟期目标）。
pub fn effective(
    sig: &MaturitySignals,
    prev_kappa: Option<f64>,
    user_strictness: u8,
    user_share: u8,
    k: &AdaptiveConsts,
) -> EffectiveStrategy {
    let k = k.clamped();
    let kappa = smooth_kappa(prev_kappa, raw_kappa(sig, &k), k.kappa_ema_alpha);

    // 权重：冷启动 = MaxUpload，成熟 = MaxBonus，按 κ 线性混合。
    let weights = scoring::lerp_weights(
        &Objective::MaxUpload.weights(),
        &Objective::MaxBonus.weights(),
        kappa,
    );

    // 严格度：把用户值当「成熟期目标」，冷启动按 strict_floor 放宽；只在 [min, 用户值] 浮动。
    let factor = k.strict_floor + (1.0 - k.strict_floor) * kappa;
    let scaled = (user_strictness as f64 * factor).round() as i64;
    let strictness = scaled.clamp(k.strictness_min as i64, user_strictness as i64).max(0) as u8;

    // 上行配额：冷启动偏上行、成熟偏魔力；用户显式禁用某类（0/100）则尊重之。
    let upload_share = match user_share {
        0 => 0,
        100 => 100,
        _ => {
            let sh = 100.0 * (k.share_cold * (1.0 - kappa) + k.share_mature * kappa);
            (sh.round() as i64).clamp(1, 99) as u8
        }
    };

    EffectiveStrategy { kappa, weights, strictness, upload_share }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(util: Option<f64>, age: i64, seeds: usize) -> MaturitySignals {
        MaturitySignals { up_util: util, oldest_seed_secs: age, total_seeds: seeds, seed_cap: 50 }
    }

    #[test]
    fn cold_start_is_loose_and_upload_first() {
        let k = AdaptiveConsts::default();
        let e = effective(&sig(Some(0.0), 0, 0), None, 50, 50, &k);
        assert!(e.kappa < 0.05, "冷启动 κ≈0");
        // 上行权重应远高于魔力权重（接近 MaxUpload）。
        assert!(e.weights.w_up > e.weights.w_bonus * 3.0);
        // 严格度放宽到 ~用户×0.2，且不低于 min。
        assert!(e.strictness <= 15, "冷启动严格度被放宽: {}", e.strictness);
        // 上行配额偏高。
        assert!(e.upload_share >= 80);
    }

    #[test]
    fn saturated_is_strict_and_bonus_first() {
        let k = AdaptiveConsts::default();
        // 上行跑满 + 槽满 + 养久 → 直接喂 prev=1 模拟已收敛。
        let e = effective(&sig(Some(1.0), 999_999_999, 50), Some(1.0), 50, 50, &k);
        assert!(e.kappa > 0.95, "成熟 κ≈1: {}", e.kappa);
        assert!(e.weights.w_bonus > e.weights.w_up * 3.0);
        assert_eq!(e.strictness, 50, "成熟期严格度=用户值");
        assert!(e.upload_share <= 40, "成熟期偏魔力配额: {}", e.upload_share);
    }

    #[test]
    fn kappa_monotone_in_utilization() {
        let k = AdaptiveConsts::default();
        let lo = raw_kappa(&sig(Some(0.2), 0, 0), &k);
        let mid = raw_kappa(&sig(Some(0.5), 0, 0), &k);
        let hi = raw_kappa(&sig(Some(0.9), 0, 0), &k);
        assert!(lo < mid && mid < hi, "κ 随上行利用率单调递增");
    }

    #[test]
    fn ema_smoothing_limits_jump() {
        let k = AdaptiveConsts::default();
        // 上一轮 κ=0，信号突然全满 → 平滑后单轮不应跳到 1，约移动 alpha(0.3)。
        let e = effective(&sig(Some(1.0), 0, 0), Some(0.0), 50, 50, &k);
        assert!(e.kappa > 0.2 && e.kappa < 0.45, "单轮 κ 受 EMA 限幅: {}", e.kappa);
    }

    #[test]
    fn clamps_extremes() {
        let k = AdaptiveConsts::default();
        // 异常超界信号也产出合法范围。
        let e = effective(&sig(Some(5.0), -10, 999), None, 50, 50, &k);
        assert!((0.0..=1.0).contains(&e.kappa));
        assert!(e.strictness >= 15 && e.strictness <= 50);
        assert!(e.upload_share >= 1 && e.upload_share <= 99);
    }

    #[test]
    fn respects_disabled_quota_classes() {
        let k = AdaptiveConsts::default();
        assert_eq!(effective(&sig(Some(0.5), 0, 10), None, 50, 0, &k).upload_share, 0);
        assert_eq!(effective(&sig(Some(0.5), 0, 10), None, 50, 100, &k).upload_share, 100);
    }

    #[test]
    fn no_limit_info_falls_back_to_slow_channel() {
        let k = AdaptiveConsts::default();
        // 无限速信息(up_util=None) + 养久且槽满 → κ 由慢通道驱动，封顶 maturity_blend。
        let raw = raw_kappa(&sig(None, 999_999_999, 50), &k);
        assert!((raw - 0.7).abs() < 1e-6, "慢通道封顶 0.7: {raw}");
    }

    #[test]
    fn steady_state_converges() {
        let k = AdaptiveConsts::default();
        let s = sig(Some(0.6), 100_000, 30);
        let mut kappa = None;
        for _ in 0..50 {
            kappa = Some(effective(&s, kappa, 50, 50, &k).kappa);
        }
        let raw = raw_kappa(&s, &k);
        assert!((kappa.unwrap() - raw).abs() < 1e-3, "稳态收敛到 raw κ");
    }
}
