//! 账号内多下载器加权分配（spec §5）。纯逻辑。

/// 一个候选下载器的分配快照。
pub struct Binding {
    /// 在 account.downloaders 中的下标。
    pub index: usize,
    pub weight: f64,
    pub used: u64,
    pub capacity_cap: Option<u64>,
    /// 下载器权威上报的当前物理可用空间。快照读取失败的下载器不应进入 bindings。
    pub physical_free: u64,
    pub managed_count: usize,
    /// 0=不限。
    pub managed_limit: usize,
}

impl Binding {
    /// 当前填充率（无 cap 视为 0，总可接收）。
    fn fill(&self) -> f64 {
        match self.capacity_cap {
            Some(cap) if cap > 0 => self.used as f64 / cap as f64,
            _ => 0.0,
        }
    }
    /// 不删旧种、不超额能否放下 `size`：`used + size ≤ capacity_cap`。无 cap 不限。
    /// （超出 cap 的突发收种走回收规划 `plan_placement`，可借用额外缓存容量。）
    fn fits(&self, size: u64) -> bool {
        if self.managed_limit > 0 && self.managed_count >= self.managed_limit { return false; }
        if size > self.physical_free {
            return false;
        }
        match self.capacity_cap {
            Some(cap) => self.used.saturating_add(size) <= cap,
            None => true,
        }
    }
    /// 分配评分：weight − 填充率（越大越欠填、越该加）。
    fn score(&self) -> f64 {
        self.weight - self.fill()
    }
}

/// 在「不删旧种即可放下候选」的绑定中，选「weight − 填充率」最大者；返回其 `index`。
pub fn select(bindings: &[Binding], size: u64) -> Option<usize> {
    bindings
        .iter()
        .filter(|b| b.fits(size))
        .max_by(|a, b| {
            a.score()
                .partial_cmp(&b.score())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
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
            physical_free: u64::MAX,
            capacity_cap: Some(cap_gb * GB),
            managed_count: 0,
            managed_limit: 0,
        }
    }

    #[test]
    fn picks_most_underfilled_vs_weight() {
        let bs = vec![b(0, 0.8, 50, 100), b(1, 0.5, 10, 100)];
        assert_eq!(select(&bs, GB), Some(1));
    }

    #[test]
    fn skips_full() {
        let bs = vec![b(0, 1.0, 100, 100), b(1, 0.1, 0, 100)];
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
            managed_count: 0,
            managed_limit: 0,
            physical_free: u64::MAX,
        }];
        assert_eq!(select(&bs, GB), Some(3));
    }

    #[test]
    fn count_budget_blocks_growth_even_with_free_disk() {
        let mut binding = b(0, 1.0, 0, 100);
        binding.managed_count = 64;
        binding.managed_limit = 64;
        assert_eq!(select(&[binding], GB), None);
    }

    #[test]
    fn physical_free_is_a_hard_guard() {
        let mut binding = b(0, 1.0, 0, 100);
        binding.physical_free = GB;
        assert_eq!(select(&[binding], 2 * GB), None);
    }

    #[test]
    fn fills_exactly_to_cap() {
        // cap 100, used 92 → 常规可放 8GB（恰好填满），放 9GB 不行（超出 cap，走回收规划）。
        let bs = vec![b(0, 1.0, 92, 100)];
        assert_eq!(select(&bs, 8 * GB), Some(0));
        assert_eq!(select(&bs, 9 * GB), None);
    }
}
