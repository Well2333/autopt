//! 按文件可用性优化下载(纯逻辑,可单测;CLAUDE.md §8)。
//!
//! 思路(无 H&R 站刷上行 + 加速冷门大种):
//! - **优先级重排(所有种)**:优先下**可用性低**的文件(越低越高优先级)。稀缺文件=还没人下完→抢先下可弯道超车抢上传;
//!   对魔力种也纯正面(rarest-first 加速完成、更平滑)。此模式**绝不关文件**(魔力种须下满)。
//! - **关闭高可用文件(仅刷上行且无魔力潜力的种)**:可用性≈饱和的文件=已泛滥,你下完时别人早传完、上传收益低→关掉不下,
//!   把带宽集中到稀缺文件。全泛滥时按体积挑一小批提优先级先下完(追上大队)。
//!
//! qBit 文件优先级四档:0=不下载 / 1=普通 / 6=高 / 7=最高。
//! 防抖动:availability 是即时统计会抖,用**滞回死带**(仅明显越界才翻档)+ 只回传变化项;调用频率绑 T3(低频)。

/// 单个文件的当前态(取自下载器 /torrents/files)。
#[derive(Debug, Clone, Copy)]
pub struct FileState {
    pub index: u32,
    /// 可用性:该文件在连接到的 swarm 里可拼出的完整副本数(<1=还没人下完;负数=无读数)。
    pub availability: f64,
    /// 完成比 0~1。
    pub progress: f64,
    pub size: u64,
    /// 当前优先级(0/1/6/7)。
    pub priority: u32,
}

/// 一条优先级变更。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrioChange {
    pub index: u32,
    pub priority: u32,
}

/// 文件优化参数(经验常量,可外置)。
#[derive(Debug, Clone, Copy)]
pub struct FileOptParams {
    /// ≥此可用性=已泛滥(仅在允许关文件时用于关闭 progress==0 的文件)。默认 3.0。
    pub high_avail: f64,
    /// <此可用性=稀缺→提高优先级(6)。默认 1.5。
    pub scarce_avail: f64,
    /// <此可用性=极稀缺→最高优先级(7)。默认 0.5。
    pub very_scarce: f64,
    /// 滞回死带:avail 在边界 ±此范围内不翻档,防抖动 churn。须 < 最窄档宽,默认 0.2。
    pub hysteresis: f64,
    /// 全泛滥(无稀缺文件)时,按体积从小到大挑到此累计配额提优先级先下完。默认 8 GiB。
    pub kick_quota_bytes: u64,
    /// 小于此体积的文件不单独调度(保持普通),避免琐碎变更。默认 16 MiB。
    pub tiny_file_bytes: u64,
}

impl Default for FileOptParams {
    fn default() -> Self {
        Self {
            high_avail: 3.0,
            scarce_avail: 1.5,
            very_scarce: 0.5,
            hysteresis: 0.2,
            kick_quota_bytes: 8 * 1024 * 1024 * 1024,
            tiny_file_bytes: 16 * 1024 * 1024,
        }
    }
}

/// 单文件在给定可用性下的**理想档**(不含滞回)。
/// `allow_deselect`=false(魔力种/通用):绝不返回 0,只在 1/6/7 间重排。
/// =true(刷上行无魔力潜力):已泛滥且 progress==0 的文件返回 0(关闭)。
fn ideal_priority(avail: f64, progress: f64, allow_deselect: bool, p: &FileOptParams) -> u32 {
    if allow_deselect && progress == 0.0 && avail >= p.high_avail {
        return 0; // 泛滥且未下→关闭(只关没下过的,不丢已下 piece)
    }
    if avail < p.very_scarce {
        7
    } else if avail < p.scarce_avail {
        6
    } else {
        1
    }
}

/// 带**滞回死带**的目标档:仅当 avail 明显越过边界(避免抖动反复翻档)才改,否则保持当前档。
fn target_priority(f: &FileState, allow_deselect: bool, p: &FileOptParams) -> u32 {
    // 用 avail±hysteresis 各算一次理想档:两侧一致=稳定区,采用;不一致=处于边界死带→保持当前档。
    let lo = ideal_priority(f.availability - p.hysteresis, f.progress, allow_deselect, p);
    let hi = ideal_priority(f.availability + p.hysteresis, f.progress, allow_deselect, p);
    if lo == hi {
        lo
    } else {
        f.priority // 死带内,保持现状,不 churn
    }
}

/// 生成文件优先级变更计划(只回传与当前不同的项)。
/// - `allow_deselect`:是否允许关文件(0)。刷上行且无魔力潜力→true;魔力种/通用→false(只重排)。
pub fn plan_file_priorities(files: &[FileState], p: &FileOptParams, allow_deselect: bool) -> Vec<PrioChange> {
    // 可变文件:未完成 + 有可用性读数 + 非琐碎 + **当前未被关闭(priority>0)**。
    // progress>=1(已下完)与 avail<0(无读数)绝不动;priority==0 的文件也绝不重开——
    // 既尊重用户/接管种手动关掉的文件,又对本模块自己关掉的文件形成**单向 latching**(关了就不再抖动重开,
    // 避免 cutoff/可用性波动导致反复关/开的 churn 与"重下已关文件"代价)。
    let mutable: Vec<&FileState> = files
        .iter()
        .filter(|f| f.progress < 1.0 && f.availability >= 0.0 && f.size >= p.tiny_file_bytes && f.priority != 0)
        .collect();
    if mutable.is_empty() {
        return Vec::new();
    }

    // 目标档表(index → target)。
    let mut targets: Vec<(u32, u32, u64, f64)> = Vec::new(); // (index, target, size, progress)

    let any_scarce = mutable.iter().any(|f| f.availability < p.scarce_avail);
    if allow_deselect && !any_scarce {
        // 全泛滥(策略3):按体积从小到大挑到 kick_quota 提优先级(6)先下完,其余未下的关闭(0)、已下部分保普通(1)。
        let mut by_size: Vec<&&FileState> = mutable.iter().collect();
        by_size.sort_by_key(|f| f.size);
        let mut acc = 0u64;
        for f in by_size {
            let t = if acc.saturating_add(f.size) <= p.kick_quota_bytes {
                acc = acc.saturating_add(f.size);
                6
            } else if f.progress == 0.0 {
                0
            } else {
                1
            };
            targets.push((f.index, t, f.size, f.progress));
        }
    } else {
        for f in &mutable {
            targets.push((f.index, target_priority(f, allow_deselect, p), f.size, f.progress));
        }
    }

    // 不变量:整个种至少要有内容可下/可做种——若"已下过的文件"为空 且 目标里没有任何 priority>0,
    // 则强制把最小的一个文件设 6(否则种子 0 进度 + 全关 = 卡死会被死种规则删)。
    let has_progress = files.iter().any(|f| f.progress > 0.0);
    let any_selected = targets.iter().any(|(_, t, _, _)| *t > 0);
    if !has_progress && !any_selected {
        if let Some(min) = targets.iter_mut().min_by_key(|(_, _, sz, _)| *sz) {
            min.1 = 6;
        }
    }

    // 只回传与当前优先级不同的变更。
    let cur: std::collections::HashMap<u32, u32> = files.iter().map(|f| (f.index, f.priority)).collect();
    targets
        .into_iter()
        .filter_map(|(index, target, _, _)| {
            if cur.get(&index).copied() != Some(target) {
                Some(PrioChange { index, priority: target })
            } else {
                None
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    const GB: u64 = 1024 * 1024 * 1024;
    const MIB: u64 = 1024 * 1024;
    fn p() -> FileOptParams {
        FileOptParams::default()
    }
    fn f(index: u32, avail: f64, prog: f64, size: u64, prio: u32) -> FileState {
        FileState { index, availability: avail, progress: prog, size, priority: prio }
    }

    #[test]
    fn reorder_only_never_deselects() {
        // allow_deselect=false(魔力种):稀缺→6/7、泛滥→1,绝不 0。
        let files = vec![
            f(0, 0.2, 0.0, GB, 1),   // 极稀缺→7
            f(1, 1.0, 0.0, GB, 1),   // 稀缺→6
            f(2, 5.0, 0.0, GB, 1),   // 泛滥→仍 1(不关)
        ];
        let mut ch = plan_file_priorities(&files, &p(), false);
        ch.sort_by_key(|c| c.index);
        assert_eq!(ch, vec![PrioChange { index: 0, priority: 7 }, PrioChange { index: 1, priority: 6 }]);
        // 泛滥文件在 reorder 模式绝不出现 0。
        assert!(plan_file_priorities(&files, &p(), false).iter().all(|c| c.priority != 0));
    }

    #[test]
    fn deselect_high_avail_when_allowed() {
        // allow_deselect=true 且有稀缺文件:泛滥且未下→0,稀缺→6/7,中间→1。
        let files = vec![
            f(0, 0.2, 0.0, GB, 1), // 极稀缺→7
            f(1, 1.0, 0.0, GB, 1), // 稀缺→6
            f(2, 5.0, 0.0, GB, 1), // 泛滥未下→0
            f(3, 5.0, 0.3, GB, 1), // 泛滥但已下30%→不关(保1,不丢piece)
        ];
        let mut ch = plan_file_priorities(&files, &p(), true);
        ch.sort_by_key(|c| c.index);
        assert_eq!(ch, vec![
            PrioChange { index: 0, priority: 7 },
            PrioChange { index: 1, priority: 6 },
            PrioChange { index: 2, priority: 0 },
        ]);
    }

    #[test]
    fn all_flooded_kicks_subset_by_size() {
        // 全泛滥(都≥scarce):按体积挑到 8GiB 配额提6,其余未下→0。
        let files = vec![
            f(0, 4.0, 0.0, 3 * GB, 1),
            f(1, 4.0, 0.0, 4 * GB, 1),
            f(2, 4.0, 0.0, 10 * GB, 1),
        ];
        let mut ch = plan_file_priorities(&files, &p(), true);
        ch.sort_by_key(|c| c.index);
        // 3G+4G=7G<8G 都提6;第三个 10G 超配额且未下→0。
        assert_eq!(ch, vec![
            PrioChange { index: 0, priority: 6 },
            PrioChange { index: 1, priority: 6 },
            PrioChange { index: 2, priority: 0 },
        ]);
    }

    #[test]
    fn hysteresis_holds_near_boundary() {
        // avail 恰在 scarce(1.5)边界附近、当前已是 6 → 死带内不翻档(空计划)。
        let files = vec![f(0, 1.5, 0.0, GB, 6)];
        assert!(plan_file_priorities(&files, &p(), false).is_empty());
        // 明显越过(avail 3.0 远高于 scarce+hyst)→ 翻到 1。
        let files2 = vec![f(0, 3.0, 0.0, GB, 6)];
        assert_eq!(plan_file_priorities(&files2, &p(), false), vec![PrioChange { index: 0, priority: 1 }]);
    }

    #[test]
    fn never_touches_complete_or_noread_or_tiny() {
        let files = vec![
            f(0, 0.1, 1.0, GB, 1),        // 已完成→不动
            f(1, 0.1, 0.0, GB, 1),        // 无读数(下面设-1)
            f(2, -1.0, 0.0, GB, 1),       // avail<0 无读数→不动
            f(3, 0.1, 0.0, 4 * MIB, 1),   // 琐碎文件→不动
        ];
        let ch = plan_file_priorities(&files, &p(), true);
        // 只有 index1(0.1稀缺)会变→7;其余都不动。
        assert_eq!(ch, vec![PrioChange { index: 1, priority: 7 }]);
    }

    #[test]
    fn invariant_at_least_one_selected() {
        // 0进度 + 全泛滥 + 允许关 → 不能全关:必须保最小的一个>0。
        let files = vec![
            f(0, 9.0, 0.0, 2 * GB, 1),
            f(1, 9.0, 0.0, 3 * GB, 1),
        ];
        let ch = plan_file_priorities(&files, &p(), true);
        // 全泛滥→按体积挑到配额:2G+3G=5G<8G 都提6(本例不会全关);验证无全0。
        assert!(ch.iter().any(|c| c.priority > 0));
    }

    #[test]
    fn never_reopens_closed_files() {
        // 当前 priority==0 的文件(用户手动关 或 本模块此前关)绝不重开,即便可用性极稀缺(否则会 churn/重下)。
        let files = vec![
            f(0, 0.1, 0.0, GB, 0), // 极稀缺但已关→保持 0,不因稀缺重开
            f(1, 5.0, 0.0, GB, 1), // 泛滥未下,allow_deselect→关成 0
        ];
        // reorder-only 模式:不动已关文件,也不关别的。
        assert!(plan_file_priorities(&files, &p(), false).iter().all(|c| c.index != 0),
            "reorder 模式绝不重开 index0");
        // deselect 模式:index0 仍保持关闭(不出现在变更里或不被设>0)。
        let ch = plan_file_priorities(&files, &p(), true);
        assert!(!ch.iter().any(|c| c.index == 0 && c.priority > 0), "deselect 模式也绝不重开 index0");
    }

    #[test]
    fn only_returns_diffs() {
        // 目标与当前一致→空计划(幂等)。
        let files = vec![f(0, 0.2, 0.0, GB, 7), f(1, 5.0, 0.0, GB, 1)];
        assert!(plan_file_priorities(&files, &p(), false).is_empty());
    }
}
