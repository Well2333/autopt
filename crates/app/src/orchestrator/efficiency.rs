//! 物理上传回报与站点记账分开。按加种批次去重，删除任务不会立即释放预算。
use super::*;

const GIB: u64 = 1 << 30;
const WINDOW: i64 = 6 * 3600;
pub(super) const HISTORY: i64 = 3 * 86400;
const TARGET: f64 = 0.04;
type Samples = HashMap<(String, i64), (u64, u64, u64)>;

#[derive(Debug)]
pub(super) struct Budget {
    count: usize,
    bytes: u64,
    yield_ratio: Option<f64>,
}

impl Budget {
    fn from_samples(now: i64, samples: Samples) -> Self {
        let (mut up, mut down, mut mature) = (0u64, 0u64, 0usize);
        let (mut count, mut committed) = (0usize, 0u64);
        for ((_, added), (size, uploaded, downloaded)) in samples {
            let age = now.saturating_sub(added);
            if age < WINDOW {
                count += 1;
                committed = committed.saturating_add(size.max(downloaded));
            }
            // 新任务先留一小时，不因起步阶段零上传而立即缩减预算。
            if (3600..HISTORY).contains(&age) && downloaded > 0 {
                mature += 1;
                up = up.saturating_add(uploaded);
                down = down.saturating_add(downloaded);
            }
        }
        let yield_ratio = (mature >= 4 && down >= 20 * GIB).then(|| up as f64 / down as f64);
        // 冷启动给半额，低收益留四分之一探索空间。数量与字节双限，防小种刷屏。
        let scale = yield_ratio.map_or(0.5, |r| (r / TARGET).clamp(0.25, 1.0));
        Self {
            count: (4 + (6.0 * scale) as usize).saturating_sub(count),
            bytes: ((128. * GIB as f64 * scale) as u64).saturating_sub(committed),
            yield_ratio,
        }
    }

    pub(super) fn allows(&self, count: usize, bytes: u64, size: u64) -> bool {
        count < self.count && size <= self.bytes.saturating_sub(bytes)
    }
}

impl Orchestrator {
    pub(super) async fn upload_budget(
        &self,
        account: &str,
        dl: &str,
        now: i64,
        list: &[DlTorrent],
        same_site: &HashSet<String>,
    ) -> Budget {
        let obs = self.state.obs.read().await.clone();
        let mut samples = Samples::new();
        match obs.upload_history(account, dl, now - HISTORY).await {
            Ok(rows) => {
                for (tid, added, size, up, down) in rows {
                    samples.insert((tid, added), (size as u64, up as u64, down as u64));
                }
            }
            Err(e) => self.state.log(
                "warn",
                format!("下载器 {dl} 上传历史读取失败，仅使用现存任务 {e}"),
            ),
        }
        for t in list {
            if !same_site.contains(&t.hash)
                || !t.tags.iter().any(|s| s == tags::ROOT)
                || !t.tags.iter().any(|s| s == tags::UPLOAD)
                || t.added_on <= now - HISTORY
            {
                continue;
            }
            let tid = tags::resolve_tid(&t.comment, &t.tags).unwrap_or_else(|| t.hash.clone());
            samples.insert((tid, t.added_on), (t.size, t.uploaded, t.downloaded));
        }
        let b = Budget::from_samples(now, samples);
        let ratio = b
            .yield_ratio
            .map_or_else(|| "样本不足".into(), |r| format!("{:.2}%", 100. * r));
        self.state.log("info", format!("账号 {account} 下载器 {dl} 近三天上行任务实传/实下 {ratio}，六小时剩余 {} 个、{:.2} GiB", b.count, b.bytes as f64/GIB as f64));
        b
    }
}

// 高竞争群体须有相应需求，大种还要有足够多的潜在接收者。
pub(super) fn viable(size_gb: f64, seeds: u64, leeches: u64) -> bool {
    leeches > 0 && (seeds < 100 || leeches >= seeds) && (size_gb <= 40. || leeches >= seeds.max(20))
}

pub(super) fn size_weight(gib: f64) -> f64 {
    // 极小种单任务贡献低，超过 20 GiB 后按平方根降低优先级。
    (gib / 2.).clamp(0.25, 1.).sqrt() * (20. / gib.max(20.)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn demand_and_cost() {
        assert!(!viable(1., 1, 0));
        assert!(!viable(4., 100, 60));
        assert!(!viable(50., 5, 10));
        assert!(viable(50., 5, 20));
        assert!(viable(1., 5, 1));
        assert!(size_weight(10.) > size_weight(80.));
        assert!(size_weight(10.) > size_weight(0.5));
    }
    #[test]
    fn actual_transfers_and_rolling_commitments() {
        let now = 1_000_000;
        let mut samples = Samples::new();
        for i in 0..4 {
            samples.insert((i.to_string(), now - 30000), (50 * GIB, 0, 5 * GIB));
        }
        samples.insert(("fresh".into(), now - 30), (20 * GIB, 0, 0));
        let low = Budget::from_samples(now, samples.clone());
        assert_eq!(low.yield_ratio, Some(0.));
        assert!(low.allows(0, 0, 12 * GIB));
        assert!(!low.allows(1, 10 * GIB, 3 * GIB));
        assert!(!low.allows(4, 0, 1));
        samples.get_mut(&("0".into(), now - 30000)).unwrap().1 = GIB;
        let high = Budget::from_samples(now, samples.clone());
        assert!(high.allows(4, 0, 108 * GIB));
        let expired = Budget::from_samples(now + HISTORY, samples);
        assert_eq!(expired.yield_ratio, None);
        assert!(expired.allows(0, 0, 64 * GIB));
    }
}
