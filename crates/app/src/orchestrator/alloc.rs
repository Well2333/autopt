//! 账号内多下载器加权分配（spec §5）。纯逻辑。

/// 一个候选下载器的分配快照。
pub struct Binding {
    /// 在 account.downloaders 中的下标。
    pub index: usize,
    pub weight: f64,
    pub used: u64,
    pub capacity_cap: Option<u64>,
    pub reserve: u64,
}

impl Binding {
    /// 当前填充率（无 cap 视为 0，总可接收）。
    fn fill(&self) -> f64 {
        match self.capacity_cap {
            Some(cap) if cap > 0 => self.used as f64 / cap as f64,
            _ => 0.0,
        }
    }
    /// 能否放下 `size`（已用 + 候选 + reserve ≤ cap；无 cap 不限）。
    fn fits(&self, size: u64) -> bool {
        match self.capacity_cap {
            Some(cap) => self.used.saturating_add(size).saturating_add(self.reserve) <= cap,
            None => true,
        }
    }
    /// 分配评分：weight − 填充率（越大越欠填、越该加）。
    fn score(&self) -> f64 {
        self.weight - self.fill()
    }
}

/// 在能放下候选的绑定中，选「weight − 填充率」最大者；返回其 `index`。
pub fn select(bindings: &[Binding], size: u64) -> Option<usize> {
    bindings
        .iter()
        .filter(|b| b.fits(size))
        .max_by(|a, b| a.score().partial_cmp(&b.score()).unwrap_or(std::cmp::Ordering::Equal))
        .map(|b| b.index)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1_073_741_824;

    fn b(index: usize, weight: f64, used_gb: u64, cap_gb: u64) -> Binding {
        Binding {
            index,
            weight,
            used: used_gb * GB,
            capacity_cap: Some(cap_gb * GB),
            reserve: 0,
        }
    }

    #[test]
    fn picks_most_underfilled_vs_weight() {
        // A: weight .8, fill .5 -> score .3 ; B: weight .5, fill .1 -> score .4 -> B 更欠填
        let bs = vec![b(0, 0.8, 50, 100), b(1, 0.5, 10, 100)];
        assert_eq!(select(&bs, GB), Some(1));
    }

    #[test]
    fn skips_full() {
        // A 满（used+size+reserve > cap），B 有空间
        let mut a = b(0, 1.0, 100, 100);
        a.reserve = 0;
        let bs = vec![a, b(1, 0.1, 0, 100)];
        assert_eq!(select(&bs, GB), Some(1));
    }

    #[test]
    fn none_when_all_full() {
        let bs = vec![b(0, 1.0, 100, 100), b(1, 1.0, 100, 100)];
        assert_eq!(select(&bs, GB), None);
    }

    #[test]
    fn uncapped_available_by_weight() {
        let bs = vec![Binding {
            index: 3,
            weight: 0.2,
            used: 999 * GB,
            capacity_cap: None,
            reserve: 0,
        }];
        assert_eq!(select(&bs, GB), Some(3));
    }
}
