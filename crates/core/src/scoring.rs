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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Objective {
    Balanced,
    MaxUpload,
    MaxBonus,
}

impl Default for Objective {
    fn default() -> Self {
        Objective::Balanced
    }
}

impl Objective {
    /// 出厂默认权重。
    pub fn weights(&self) -> ScoringWeights {
        match self {
            Objective::Balanced => ScoringWeights {
                w_up: 1.0,
                w_bonus: 1.0,
                w_free: 0.5,
                w_sat: 0.5,
                w_idle: 0.5,
            },
            Objective::MaxUpload => ScoringWeights {
                w_up: 2.0,
                w_bonus: 0.3,
                w_free: 1.0,
                w_sat: 0.8,
                w_idle: 0.8,
            },
            Objective::MaxBonus => ScoringWeights {
                w_up: 0.3,
                w_bonus: 2.0,
                w_free: 0.4,
                w_sat: 0.1,
                w_idle: 0.3,
            },
        }
    }
}

/// 同优先级淘汰粒度（spec §19.2）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvictionGranularity {
    /// 优先删小种，保住大种（默认）。
    PreserveLarge,
    /// 优先删大种，少删几个。
    FewestDeletions,
    /// 背包式选「刚好腾够」。
    MinOvershoot,
}

impl Default for EvictionGranularity {
    fn default() -> Self {
        EvictionGranularity::PreserveLarge
    }
}

/// 魔力速率估算：体积大、做种久、做种人少 → 更高。归一到「每 GB·小时」量级。
pub fn estimate_bonus_rate(mv: &ManagedView) -> f64 {
    let rarity = 1.0 / (1.0 + mv.seeders as f64); // 人越少越高
    let mult = mv.discount.upload_multiplier();
    mv.size_gb * rarity * mult
}

/// 上传速率归一（MB/s，log 压缩避免极端值主导）。
fn upload_rate_norm(mv: &ManagedView) -> f64 {
    let mbps = mv.upload_speed as f64 / 1_048_576.0;
    (1.0 + mbps).ln()
}

/// 饱和惩罚：有人做种却没人下载，边际上传贡献低。
fn saturation_penalty(mv: &ManagedView) -> f64 {
    if mv.leechers == 0 {
        (mv.seeders as f64).min(50.0) / 10.0
    } else {
        0.0
    }
}

/// 闲置惩罚：长期零上传。
fn idle_penalty(mv: &ManagedView) -> f64 {
    if mv.upload_speed == 0 {
        (mv.idle_secs as f64 / 3600.0).min(48.0) / 12.0
    } else {
        0.0
    }
}

/// 综合价值分（越高越值得保留）。
pub fn value(mv: &ManagedView, w: &ScoringWeights) -> f64 {
    w.w_up * upload_rate_norm(mv) + w.w_bonus * estimate_bonus_rate(mv)
        + w.w_free * if mv.is_free { 1.0 } else { 0.0 }
        - w.w_sat * saturation_penalty(mv)
        - w.w_idle * idle_penalty(mv)
}

/// 单位空间收益（用于回收排序）。
pub fn value_per_gb(mv: &ManagedView, w: &ScoringWeights) -> f64 {
    value(mv, w) / mv.size_gb.max(1e-6)
}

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
        // 三个同「单位空间价值」：leechers>0 消除饱和惩罚、零上传零闲置，value/gb 仅取决于 rarity（相同）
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
    fn select_zero_need_is_empty() {
        let w = Objective::Balanced.weights();
        let views = vec![mv(1.0, 0, 1, 0, false)];
        let ranked = rank_candidates(&views, &w, false);
        assert!(
            select_for_space(&views, &ranked, 0, EvictionGranularity::PreserveLarge, &w).is_empty()
        );
    }
}
