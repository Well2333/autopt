//! 磁盘 / 配额准入计算（spec §10）。纯函数，便于测试。

/// 存储池准入参数。
#[derive(Debug, Clone)]
pub struct AdmissionParams {
    /// 下载器/系统上报的可用空间。
    pub available: u64,
    /// 在途下载占用（未完成种子的剩余字节之和）。
    pub in_flight: u64,
    /// 预留阈值：准入后须保留的最小空闲。
    pub reserve: u64,
    /// 配额上限（autopt 可用空间上限，如 1TB）；None 表示不限。
    pub capacity_cap: Option<u64>,
    /// autopt 当前已用（在管种子大小之和），用于 capacity_cap 判定。
    pub used_by_autopt: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    Admit,
    /// 拒绝并附原因。
    Reject(RejectReason),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RejectReason {
    /// 预留阈值无法满足。
    InsufficientSpace,
    /// 超出 autopt 配额上限。
    OverCapacityCap,
}

impl AdmissionParams {
    /// 预计加入 `candidate_size` 字节后的判定。
    pub fn evaluate(&self, candidate_size: u64) -> Admission {
        let projected_free = self.available.saturating_sub(self.in_flight);
        if projected_free < candidate_size.saturating_add(self.reserve) {
            return Admission::Reject(RejectReason::InsufficientSpace);
        }
        if let Some(cap) = self.capacity_cap {
            if self.used_by_autopt.saturating_add(candidate_size) > cap {
                return Admission::Reject(RejectReason::OverCapacityCap);
            }
        }
        Admission::Admit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(available: u64, in_flight: u64, reserve: u64, cap: Option<u64>, used: u64) -> AdmissionParams {
        AdmissionParams {
            available,
            in_flight,
            reserve,
            capacity_cap: cap,
            used_by_autopt: used,
        }
    }

    const GB: u64 = 1_073_741_824;

    #[test]
    fn admits_when_room() {
        let params = p(100 * GB, 0, 10 * GB, None, 0);
        assert_eq!(params.evaluate(20 * GB), Admission::Admit);
    }

    #[test]
    fn rejects_when_below_reserve() {
        let params = p(30 * GB, 0, 10 * GB, None, 0);
        // 25 + 10 reserve = 35 > 30 available
        assert_eq!(
            params.evaluate(25 * GB),
            Admission::Reject(RejectReason::InsufficientSpace)
        );
    }

    #[test]
    fn in_flight_reduces_projected_free() {
        let params = p(50 * GB, 30 * GB, 5 * GB, None, 0);
        // projected_free = 20G; 20 + 5 = 25 > 20
        assert_eq!(
            params.evaluate(20 * GB),
            Admission::Reject(RejectReason::InsufficientSpace)
        );
        assert_eq!(params.evaluate(10 * GB), Admission::Admit);
    }

    #[test]
    fn capacity_cap_enforced() {
        // 1TB cap, already used 990G, candidate 20G -> over cap
        let cap = 1024 * GB;
        let params = p(500 * GB, 0, 0, Some(cap), 1010 * GB);
        assert_eq!(
            params.evaluate(20 * GB),
            Admission::Reject(RejectReason::OverCapacityCap)
        );
        let params2 = p(500 * GB, 0, 0, Some(cap), 1000 * GB);
        assert_eq!(params2.evaluate(20 * GB), Admission::Admit);
    }
}
