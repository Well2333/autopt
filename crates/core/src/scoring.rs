//! PT 收益经济学价值评分与回收候选选择（spec §18/§19）。纯逻辑。

use serde::{Deserialize, Serialize};

use crate::model::ManagedView;

/// 价值分各分量权重。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ScoringWeights {
    pub w_up: f64,
    pub w_bonus: f64,
    pub w_free: f64,
    pub w_sat: f64,
    pub w_idle: f64,
}

/// 优化目标预设。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Objective {
    #[default]
    Balanced,
    MaxUpload,
    MaxBonus,
}

impl Objective {
    /// 出厂默认权重。
    pub fn weights(&self) -> ScoringWeights {
        match self {
            // 均衡：上传与魔力对等，免费有实质权重；惩罚适中（各分量已归一到可比尺度）。
            Objective::Balanced => ScoringWeights {
                w_up: 1.0,
                w_bonus: 1.0,
                w_free: 0.8,
                w_sat: 0.5,
                w_idle: 0.5,
            },
            Objective::MaxUpload => ScoringWeights {
                w_up: 2.2,
                w_bonus: 0.3,
                w_free: 1.2,
                w_sat: 0.9,
                w_idle: 0.9,
            },
            Objective::MaxBonus => ScoringWeights {
                w_up: 0.3,
                w_bonus: 2.2,
                w_free: 0.4,
                w_sat: 0.1,
                w_idle: 0.3,
            },
        }
    }
}

/// 饱和映射 x/(x+k) → [0,1)，k 为半饱和点。用于把无界量归一到可比尺度。
#[inline]
fn sat(x: f64, k: f64) -> f64 {
    let x = x.max(0.0);
    x / (x + k)
}

/// 同优先级淘汰粒度（spec §19.2）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvictionGranularity {
    /// 优先删小种，保住大种（默认）。
    #[default]
    PreserveLarge,
    /// 优先删大种，少删几个。
    FewestDeletions,
    /// 背包式选「刚好腾够」。
    MinOvershoot,
}

const SQRT2: f64 = std::f64::consts::SQRT_2;
/// 官方种子相对基础贡献的加权系数（其加成独立、体积超线性、无 50 做种上限）。
const OFFICIAL_K: f64 = 0.5;
/// candidate_score 中魔力分量的归一参考（≈ 50GB 独种的基础贡献量级），
/// 使之与上传/免费分量（0..2）尺度可比、加权才有意义。
const BONUS_NORM: f64 = 120.0;

/// 做种稀缺因子（m-team 官方公式）：`1 + √2·10^(-(N-1)/(N0-1))`，N0=7。
/// 独种(N=1)=2.414 最大；约 13 人以上趋于下限 1。做种人越少加成越高。
#[inline]
fn rarity(seeders: u64) -> f64 {
    1.0 + SQRT2 * 10f64.powf(-((seeders as f64) - 1.0) / 6.0)
}

/// 单个种子魔力贡献的两部分：(基础做种值 A 的单项, 官方加成 P 的单项)。
/// 基础项 ∝ S × 稀缺（线性、受 50 做种上限约束）；官方项 ∝ S^1.5 × 稀缺（超线性、无上限）。
/// 时间因子（随存活时间趋于 1）在长期做种下视为饱和，略去。
fn bonus_parts(mv: &ManagedView) -> (f64, f64) {
    let r = rarity(mv.seeders);
    let base = mv.size_gb * r;
    let official = if mv.official {
        OFFICIAL_K * mv.size_gb.powf(1.5) * r
    } else {
        0.0
    };
    (base, official)
}

/// 单个种子的「魔力贡献」近似（m-team 官方公式）。越大越值得保留 / 下载。
pub fn estimate_bonus_rate(mv: &ManagedView) -> f64 {
    let (base, official) = bonus_parts(mv);
    base + official
}

/// 免费分 [0,1]：免费基础分 0.6，free 窗口越长加成越高（有更多时间产生上传）。
fn free_credit(mv: &ManagedView) -> f64 {
    if !mv.is_free {
        return 0.0;
    }
    0.6 + 0.4 * sat(mv.free_remaining_secs as f64, 24.0 * 3600.0)
}

/// 上传速率归一（MB/s，log 压缩避免极端值主导）。
fn upload_rate_norm(mv: &ManagedView) -> f64 {
    let mbps = mv.upload_speed as f64 / 1_048_576.0;
    (1.0 + mbps).ln()
}

/// 饱和惩罚 [0,1]：有人做种却没人下载，边际上传贡献低；做种越多惩罚越大。
fn saturation_penalty(mv: &ManagedView) -> f64 {
    if mv.leechers == 0 {
        sat(mv.seeders as f64, 50.0)
    } else {
        0.0
    }
}

/// 闲置惩罚 [0,1]：长期零上传，闲置越久惩罚越大。
fn idle_penalty(mv: &ManagedView) -> f64 {
    if mv.upload_speed == 0 {
        sat(mv.idle_secs as f64 / 3600.0, 12.0)
    } else {
        0.0
    }
}

/// 综合价值分（越高越值得保留）。用于在管种子的回收排序。
pub fn value(mv: &ManagedView, w: &ScoringWeights) -> f64 {
    w.w_up * upload_rate_norm(mv) + w.w_bonus * estimate_bonus_rate(mv) + w.w_free * free_credit(mv)
        - w.w_sat * saturation_penalty(mv)
        - w.w_idle * idle_penalty(mv)
}

/// 单位空间收益（用于回收排序）。
pub fn value_per_gb(mv: &ManagedView, w: &ScoringWeights) -> f64 {
    value(mv, w) / mv.size_gb.max(1e-6)
}

/// 基础做种值已饱和（账号同站做种数 ≥ 50 上限）时，非官方种子的基础魔力贡献折扣系数。
/// 此时再加非官方种子几乎不增基础魔力，价值转移到官方加成(无上限)与上传量。
const SATURATED_BASE_FACTOR: f64 = 0.25;

/// 候选种子的「优秀度」评分（用于扫描时挑选最值得下的种子）。
///
/// 魔力分量采用 m-team 官方做种公式的单种贡献（基础项体积线性、官方项 S^1.5 超线性、
/// 稀缺加成），归一后与「上传量预期（leechers·折扣）」「免费加成」按账号 `objective`
/// 权重综合。**偏好大体积、冷门、官方的种子（集中优于分散）**。越高越值得下载。
///
/// `base_saturated`：账号同站做种数（含**非托管同站种子**，即用户自有种子）已达 50 上限时，
/// 基础做种魔力不再随新增非官方种子增长，故折扣其基础项——此时优先官方/高上传种子。
pub fn candidate_score(mv: &ManagedView, w: &ScoringWeights, base_saturated: bool) -> f64 {
    let mult = mv.discount.upload_multiplier(); // 2xfree → 上传按 2 倍计入
                                                // 上传预期 [0,2]：需求(leechers) 经 sat 归一，再乘折扣加成
    let upload_expect = sat(mv.leechers as f64, 8.0) * mult;
    // 魔力贡献：基础项 + 官方项（官方无 50 上限）。饱和时折扣非官方基础项。
    let (base, official) = bonus_parts(mv);
    let base_eff = if base_saturated { base * SATURATED_BASE_FACTOR } else { base };
    let bonus = (base_eff + official) / BONUS_NORM;
    let free = free_credit(mv);
    // 复用 w_sat 抑制「无人下载」的种子（上传预期为 0 时）
    let sat_pen = if mv.leechers == 0 { sat(mv.seeders as f64, 50.0) } else { 0.0 };
    w.w_up * upload_expect + w.w_bonus * bonus + w.w_free * free - w.w_sat * sat_pen
}

/// 「上传潜力」[0,2)：衡量一个种子能带来多少上传量，用于判断是否值得动用「额外缓存容量」。
///
/// = 需求 × 折扣倍数 × 体积：
/// - 需求 `sat(leechers,8)` [0,1)：有人下载才能上传，下载者越多潜力越大；leechers=0 → 0。
/// - 折扣倍数 {1,2}：2xfree 上传翻倍计入，ROI 最高。
/// - 体积 `sat(size_gb,30)` [0,1)：单个下载者能从你这取走的数据越多，总上传潜力越大。
///
/// 三者相乘，使「冷门 / 小种 / 无人下载」自然落到很低分——只有又热、又大、（最好 2xfree）的
/// 种子才拿得到高分，配得上稀缺的突发缓存空间。
pub fn upload_potential(mv: &ManagedView) -> f64 {
    let demand = sat(mv.leechers as f64, 8.0);
    let volume = sat(mv.size_gb, 30.0);
    demand * mv.discount.upload_multiplier() * volume
}

/// 动用「额外缓存容量」收种的上传潜力门槛：低于此值不配占用突发空间。
/// 0.5 ≈「很热的大体积普通 free（如 ~50GB、100+ 下载者）」或「中等热度的 2xfree 大种」。
pub const HIGH_UPLOAD_POTENTIAL: f64 = 0.5;

/// 是否可作为回收候选（保护 / HnR 守卫）。
pub fn reclaim_eligible(mv: &ManagedView, allow_break_hnr: bool) -> bool {
    if mv.protected {
        return false;
    }
    mv.hnr_satisfied || allow_break_hnr
}

/// 把可回收候选按「单位空间收益」升序排序，返回原始下标。
pub fn rank_candidates(views: &[ManagedView], w: &ScoringWeights, allow_break_hnr: bool) -> Vec<usize> {
    let mut idx: Vec<usize> = views
        .iter()
        .enumerate()
        .filter(|(_, mv)| reclaim_eligible(mv, allow_break_hnr))
        .map(|(i, _)| i)
        .collect();
    idx.sort_by(|&a, &b| {
        value_per_gb(&views[a], w)
            .partial_cmp(&value_per_gb(&views[b], w))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    idx
}

/// 为腾出 `need_bytes` 选择要删除的候选下标。
/// `ranked` 已按价值升序；`w` 为排序所用权重（用于在同价值组内做体积次级排序）。
pub fn select_for_space(
    views: &[ManagedView],
    ranked: &[usize],
    need_bytes: u64,
    granularity: EvictionGranularity,
    w: &ScoringWeights,
) -> Vec<usize> {
    if need_bytes == 0 {
        return vec![];
    }
    match granularity {
        EvictionGranularity::PreserveLarge | EvictionGranularity::FewestDeletions => {
            // 价值为主键（保持低价值优先），同价值组内按体积做次级排序。
            let mut order = ranked.to_vec();
            order.sort_by(|&a, &b| {
                let va = value_per_gb(&views[a], w);
                let vb = value_per_gb(&views[b], w);
                match va.partial_cmp(&vb).unwrap_or(std::cmp::Ordering::Equal) {
                    std::cmp::Ordering::Equal => {
                        if granularity == EvictionGranularity::PreserveLarge {
                            views[a].size_bytes.cmp(&views[b].size_bytes) // 小的先
                        } else {
                            views[b].size_bytes.cmp(&views[a].size_bytes) // 大的先
                        }
                    }
                    other => other,
                }
            });
            accumulate(views, &order, need_bytes)
        }
        EvictionGranularity::MinOvershoot => min_overshoot(views, ranked, need_bytes),
    }
}

fn accumulate(views: &[ManagedView], order: &[usize], need_bytes: u64) -> Vec<usize> {
    let mut freed = 0u64;
    let mut chosen = vec![];
    for &i in order {
        if freed >= need_bytes {
            break;
        }
        freed += views[i].size_bytes;
        chosen.push(i);
    }
    chosen
}

/// 贪心近似「刚好腾够」：在低价值候选里挑使溢出最小的组合。
fn min_overshoot(views: &[ManagedView], ranked: &[usize], need_bytes: u64) -> Vec<usize> {
    // 先按价值升序取一个能覆盖的前缀，再尝试用更小的单个候选替换以减少溢出。
    let base = accumulate(views, ranked, need_bytes);
    let base_freed: u64 = base.iter().map(|&i| views[i].size_bytes).sum();
    if base.is_empty() {
        return base;
    }
    // 尝试：去掉最后一个，换成「刚好补足」的最小候选。
    let mut best = base.clone();
    let mut best_overshoot = base_freed.saturating_sub(need_bytes);
    let without_last = &base[..base.len() - 1];
    let freed_wo: u64 = without_last.iter().map(|&i| views[i].size_bytes).sum();
    if freed_wo < need_bytes {
        let still_need = need_bytes - freed_wo;
        // 在 ranked 里找未选中、size >= still_need 且溢出最小者
        if let Some(&pick) = ranked
            .iter()
            .filter(|i| !without_last.contains(i) && views[**i].size_bytes >= still_need)
            .min_by_key(|i| views[**i].size_bytes)
        {
            let overshoot = (freed_wo + views[pick].size_bytes) - need_bytes;
            if overshoot < best_overshoot {
                best = without_last.to_vec();
                best.push(pick);
                best_overshoot = overshoot;
            }
        }
    }
    let _ = best_overshoot;
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Discount;
    use std::collections::BTreeMap;

    fn mv(size_gb: f64, up_speed: u64, seeders: u64, leechers: u64, free: bool) -> ManagedView {
        ManagedView {
            site_id: "mteam".into(),
            torrent_id: "1".into(),
            info_hash: "h".into(),
            name: "n".into(),
            size_bytes: (size_gb * 1_073_741_824.0) as u64,
            size_gb,
            save_path: "/d".into(),
            state: "seeding".into(),
            uploaded_bytes: 0,
            ratio: 1.0,
            upload_speed: up_speed,
            seeding_secs: 100_000,
            idle_secs: 0,
            min_seed_secs: 0,
            target_ratio: 0.0,
            hnr_satisfied: true,
            protected: false,
            discount: if free { Discount::Free } else { Discount::Normal },
            is_free: free,
            free_remaining_secs: if free { 9999 } else { 0 },
            seeders,
            leechers,
            upload_per_gb: 0.0,
            official: false,
            site_extra: BTreeMap::new(),
        }
    }

    #[test]
    fn objective_default_balanced() {
        assert_eq!(Objective::default(), Objective::Balanced);
    }

    #[test]
    fn higher_upload_scores_higher_under_max_upload() {
        let w = Objective::MaxUpload.weights();
        let slow = mv(5.0, 0, 2, 1, false);
        let fast = mv(5.0, 10 * 1_048_576, 2, 1, false);
        assert!(value(&fast, &w) > value(&slow, &w));
    }

    #[test]
    fn bonus_rate_favours_large_rare() {
        let big_rare = mv(50.0, 0, 1, 0, false);
        let small_common = mv(1.0, 0, 30, 0, false);
        assert!(estimate_bonus_rate(&big_rare) > estimate_bonus_rate(&small_common));
    }

    #[test]
    fn upload_potential_gate() {
        // 无人下载 → 0；又热又大 + 2xfree → 远超门槛；普通小冷种 → 低于门槛。
        let no_demand = mv(100.0, 0, 5, 0, true);
        assert_eq!(upload_potential(&no_demand), 0.0);

        let mut hot_big_2x = mv(100.0, 0, 5, 40, true);
        hot_big_2x.discount = Discount::Free2x;
        assert!(upload_potential(&hot_big_2x) >= HIGH_UPLOAD_POTENTIAL);

        let small_lukewarm = mv(8.0, 0, 5, 3, true); // 普通 free、3 下载者、8GB
        assert!(upload_potential(&small_lukewarm) < HIGH_UPLOAD_POTENTIAL);

        // 体积/折扣相同，下载者越多上传潜力越高。
        let few = mv(50.0, 0, 5, 2, true);
        let many = mv(50.0, 0, 5, 40, true);
        assert!(upload_potential(&many) > upload_potential(&few));

        // 标定：很热的大体积普通 free（~47GB、100 下载者）应过门槛；
        // 但同体积仅 30 下载者的普通 free 不算「非常高」，不应过门槛。
        let hot_big_free = mv(47.0, 0, 8, 100, true);
        assert!(upload_potential(&hot_big_free) >= HIGH_UPLOAD_POTENTIAL);
        let warm_big_free = mv(47.0, 0, 8, 30, true);
        assert!(upload_potential(&warm_big_free) < HIGH_UPLOAD_POTENTIAL);
    }

    #[test]
    fn rarity_matches_mteam_values() {
        // m-team 官方：独种 ≈ 2.414，7 人 ≈ 1.14，13+ 趋近 1
        assert!((rarity(1) - 2.4142).abs() < 0.001);
        assert!((rarity(7) - 1.1414).abs() < 0.001);
        assert!(rarity(20) < 1.05);
    }

    #[test]
    fn bonus_is_linear_in_size_for_base() {
        // 基础做种值线性于体积：100GB 贡献 ≈ 10× 10GB（同稀缺）
        let a = estimate_bonus_rate(&mv(10.0, 0, 5, 0, false));
        let b = estimate_bonus_rate(&mv(100.0, 0, 5, 0, false));
        assert!((b / a - 10.0).abs() < 0.01);
    }

    #[test]
    fn official_boosts_and_is_superlinear() {
        // 官方种子加成更高，且体积超线性（大种尤甚）
        let mut off = mv(100.0, 0, 5, 0, false);
        off.official = true;
        let plain = mv(100.0, 0, 5, 0, false);
        assert!(estimate_bonus_rate(&off) > estimate_bonus_rate(&plain));
        // 官方 1TB / 官方 100GB 的「单位体积」收益应随体积上升（S^1.5 超线性）
        let mut big = mv(1024.0, 0, 5, 0, false);
        big.official = true;
        let per_gb_big = estimate_bonus_rate(&big) / big.size_gb;
        let per_gb_small = estimate_bonus_rate(&off) / off.size_gb;
        assert!(per_gb_big > per_gb_small);
    }

    #[test]
    fn candidate_prefers_large_over_small_same_efficiency() {
        // 集中优于分散：同稀缺/免费下，大种候选评分更高
        let w = Objective::Balanced.weights();
        let big = mv(100.0, 0, 5, 10, true);
        let small = mv(5.0, 0, 5, 10, true);
        assert!(candidate_score(&big, &w, false) > candidate_score(&small, &w, false));
    }

    #[test]
    fn candidate_official_outranks_plain() {
        let w = Objective::Balanced.weights();
        let mut off = mv(50.0, 0, 5, 10, true);
        off.official = true;
        let plain = mv(50.0, 0, 5, 10, true);
        assert!(candidate_score(&off, &w, false) > candidate_score(&plain, &w, false));
    }

    #[test]
    fn saturation_discounts_plain_not_official() {
        // 做种已达 50 上限：非官方基础魔力被折扣（分降低）；官方因 P 无上限基本不受影响
        let w = Objective::Balanced.weights();
        let plain = mv(80.0, 0, 5, 0, false); // leech0 → 仅靠基础魔力
        assert!(candidate_score(&plain, &w, true) < candidate_score(&plain, &w, false));
        // 饱和后，官方种子应明显优于同体积非官方（基础被折扣、官方加成保留）
        let mut off = mv(80.0, 0, 5, 0, false);
        off.official = true;
        assert!(candidate_score(&off, &w, true) > candidate_score(&plain, &w, true));
    }

    #[test]
    fn protected_and_hnr_excluded() {
        let w = Objective::Balanced.weights();
        let mut p = mv(1.0, 0, 1, 0, false);
        p.protected = true;
        let mut h = mv(1.0, 0, 1, 0, false);
        h.hnr_satisfied = false;
        let views = vec![p, h, mv(1.0, 0, 1, 0, false)];
        let ranked = rank_candidates(&views, &w, false);
        assert_eq!(ranked, vec![2]); // 仅第三个可回收
        // 允许突破 HnR 后，h 也进入
        let ranked2 = rank_candidates(&views, &w, true);
        assert!(ranked2.contains(&1));
        assert!(!ranked2.contains(&0)); // protected 仍排除
    }

    #[test]
    fn ranked_lowest_value_per_gb_first() {
        let w = Objective::MaxUpload.weights();
        let high = mv(2.0, 20 * 1_048_576, 1, 5, true); // 高上传+free
        let low = mv(2.0, 0, 40, 0, false); // 零上传+饱和
        let views = vec![high, low];
        let ranked = rank_candidates(&views, &w, false);
        assert_eq!(ranked[0], 1); // low 先被回收
    }

    #[test]
    fn preserve_large_deletes_small_first() {
        let w = Objective::Balanced.weights();
        // 三个同「单位空间价值」：leechers>0 消除饱和惩罚、零上传零闲置、同 seeders/free，
        // value = w_bonus·size·rarity ⇒ value_per_gb = w_bonus·rarity，与体积无关（相同）。
        let small = mv(2.0, 0, 5, 5, false);
        let mid = mv(10.0, 0, 5, 5, false);
        let big = mv(40.0, 0, 5, 5, false);
        let views = vec![big, mid, small]; // 顺序打乱
        let ranked = rank_candidates(&views, &w, false);
        let need = (3.0 * 1_073_741_824.0) as u64; // 需 3GB
        // preserve_large：先删小的，不动 40GB 大种
        let chosen = select_for_space(&views, &ranked, need, EvictionGranularity::PreserveLarge, &w);
        assert!(chosen.iter().all(|&i| views[i].size_gb < 40.0));
        // fewest：直接删一个大的覆盖
        let chosen2 =
            select_for_space(&views, &ranked, need, EvictionGranularity::FewestDeletions, &w);
        assert_eq!(chosen2.len(), 1);
        assert_eq!(views[chosen2[0]].size_gb, 40.0);
    }

    #[test]
    fn candidate_more_leechers_scores_higher() {
        // 上传量预期：等待者越多越值得下
        let w = Objective::Balanced.weights();
        let hot = mv(5.0, 0, 3, 50, true);
        let cold = mv(5.0, 0, 3, 1, true);
        assert!(candidate_score(&hot, &w, false) > candidate_score(&cold, &w, false));
    }

    #[test]
    fn candidate_2xfree_beats_free() {
        let w = Objective::Balanced.weights();
        let mut twox = mv(20.0, 0, 5, 10, true);
        twox.discount = Discount::Free2x;
        let free = mv(20.0, 0, 5, 10, true);
        assert!(candidate_score(&twox, &w, false) > candidate_score(&free, &w, false));
    }

    #[test]
    fn candidate_free_beats_paid_under_balanced() {
        let w = Objective::Balanced.weights();
        let free = mv(20.0, 0, 5, 10, true);
        let paid = mv(20.0, 0, 5, 10, false);
        assert!(candidate_score(&free, &w, false) > candidate_score(&paid, &w, false));
    }

    #[test]
    fn candidate_longer_free_window_scores_higher() {
        let w = Objective::Balanced.weights();
        let mut long = mv(20.0, 0, 5, 10, true);
        long.free_remaining_secs = 7 * 86_400;
        let mut short = mv(20.0, 0, 5, 10, true);
        short.free_remaining_secs = 3600;
        assert!(candidate_score(&long, &w, false) > candidate_score(&short, &w, false));
    }

    #[test]
    fn select_zero_need_is_empty() {
        let w = Objective::Balanced.weights();
        let views = vec![mv(1.0, 0, 1, 0, false)];
        let ranked = rank_candidates(&views, &w, false);
        assert!(
            select_for_space(&views, &ranked, 0, EvictionGranularity::PreserveLarge, &w).is_empty()
        );
    }
}
