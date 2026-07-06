//! 做种魔力模型（站点标定的注入点，CLAUDE.md §9）。
//!
//! 「做种魔力」的三条原语——稀缺因子 `rarity`、时间因子 `time_factor`、官方乘子
//! `official_multiplier`——以及「50 普通魔力槽」容量，都是**具体站点**（当前 m-team/NexusPHP）
//! 的经验标定，**不该写死在站点无关的 `scoring`**。故抽成 `MagicModel`：`scoring` 只认这个抽象、
//! 由站点适配器（`SiteAdapter::magic_model()`）注入具体标定。默认 = m-team（`MagicModel::mteam()`），
//! 使未接入自定义标定的调用方行为与历史逐位一致。

use serde::{Deserialize, Serialize};

/// 做种魔力标定参数集。字段即公式常量，替代散落在 `scoring` 里的硬编码。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MagicModel {
    /// 稀缺因子系数 `c`：`rarity(N)=1 + c·10^(-(N-1)/d)`。m-team=√2。
    pub rarity_coeff: f64,
    /// 稀缺因子衰减分母 `d`（= 官方公式 `N0-1`）：`rarity(N)=1 + c·10^(-(N-1)/d)`。m-team=6（N0=7）。
    pub rarity_decay: f64,
    /// 时间因子半衰周数 `T0`（周）：`time_factor(age)=1 − 10^(−周/T0)`。m-team=4。
    pub time_half_weeks: f64,
    /// 官方种魔力溢价 `p`（有界乘子 1+p）。m-team=0.25（+25%）。
    pub official_premium: f64,
    /// 非官方「魔力槽」容量：非官方种仅魔力最高的这些个计魔力（官方 bypass、独立无上限）。m-team=50。
    pub regular_slot_cap: usize,
}

impl MagicModel {
    /// m-team / NexusPHP 精确标定（历史硬编码值，保证行为逐位一致）。
    pub fn mteam() -> Self {
        MagicModel {
            rarity_coeff: std::f64::consts::SQRT_2,
            rarity_decay: 6.0,
            time_half_weeks: 4.0,
            official_premium: 0.25,
            regular_slot_cap: 50,
        }
    }

    /// 做种稀缺因子 `1 + c·10^(-(N-1)/d)`（m-team：独种 N=1≈2.414 最大，约 13 人以上趋下限 1）。
    /// 公式定义域 N≥1；`seeders` 可能为 0（站点数据缺失）→ 按独种(1)处理，否则 N=0 会得到 >独种的反常值，
    /// 把「未知做种数」误判成「比独种还稀缺」而虚高魔力。
    #[inline]
    pub fn rarity(&self, seeders: u64) -> f64 {
        let n = seeders.max(1) as f64;
        1.0 + self.rarity_coeff * 10f64.powf(-(n - 1.0) / self.rarity_decay)
    }

    /// 官方有界乘子 (1+p)：官方种 1+official_premium，普通种 1.0。与体积**无关**（线性）。
    #[inline]
    pub fn official_multiplier(&self, official: bool) -> f64 {
        if official {
            1.0 + self.official_premium
        } else {
            1.0
        }
    }

    /// 时间(种龄)因子 `1−10^(−种龄周/T0)`：新种<1、T0 周≈0.9、2·T0 周后≈1。
    /// `age_secs<=0`（未知，如接管的老种无站点发布时间）→ 1.0（视为成熟，不惩罚——老种本就趋 1）。
    #[inline]
    pub fn time_factor(&self, age_secs: i64) -> f64 {
        if age_secs <= 0 {
            return 1.0;
        }
        let weeks = age_secs as f64 / (7.0 * 86_400.0);
        1.0 - 10f64.powf(-weeks / self.time_half_weeks)
    }
}

/// 默认 = m-team 标定（未注入自定义站点标定的调用方行为不变）。
impl Default for MagicModel {
    fn default() -> Self {
        Self::mteam()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mteam_rarity_matches_reference() {
        let m = MagicModel::mteam();
        assert!((m.rarity(1) - 2.4142).abs() < 0.001);
        assert!((m.rarity(7) - 1.1414).abs() < 0.001);
        assert!(m.rarity(20) < 1.05);
        assert_eq!(m.rarity(0), m.rarity(1));
    }

    #[test]
    fn mteam_time_factor_matches_reference() {
        let m = MagicModel::mteam();
        let week = 7 * 86_400;
        assert_eq!(m.time_factor(0), 1.0);
        assert!(m.time_factor(week) < 0.6);
        assert!((m.time_factor(4 * week) - 0.9).abs() < 0.02);
        assert!(m.time_factor(12 * week) > 0.99);
    }

    #[test]
    fn mteam_official_multiplier() {
        let m = MagicModel::mteam();
        assert!((m.official_multiplier(true) - 1.25).abs() < 1e-9);
        assert_eq!(m.official_multiplier(false), 1.0);
    }

    #[test]
    fn default_is_mteam() {
        assert_eq!(MagicModel::default(), MagicModel::mteam());
    }
}
