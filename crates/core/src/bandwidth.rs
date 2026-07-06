//! 限期下载的「有效可持续下载速率」估计（纯函数，便于测试）。
//!
//! 加种门控用「带宽 × 剩余时间」估容量做准入。若直接用**配置的名义限速**(`dl_limit`)当带宽，
//! 对「限速远高于真实吞吐」的下载器（如网络受限的 NAS：连接池打满 / 端口转发失效 / 连不上 seed）
//! 会把容量高估几十~上百倍，于是在限免窗口猛加一堆根本下不完的大种，临期全被停载成僵尸。
//!
//! 本模块把名义速率按**近 1h 实测下行 EMA** 封顶，但**仅当该下载器确有足够 backlog**
//! （`committed ≥ 名义速率 × DEMAND_SECS`）时才封顶——否则（空闲 / 无 backlog）保持名义速率，
//! 避免误伤「下得快所以当前恰好没在下、聚合实测≈0」的快盒（committed≈0 = 没活干，非没能力）。

/// 判定「确有下载需求(backlog)」的门槛：committed 至少相当于名义速率 `DEMAND_SECS` 秒的量。
/// 低于此说明管道本没喂满，低实测速不构成「无能力」证据，不该采信去压低容量。
pub const DEMAND_SECS: u64 = 60;

/// 「吞吐饥饿」判定比：实测吞吐低于名义速率 1/STUCK_RATIO 且有 backlog → 明显下不动（疑似网络故障）。
pub const STUCK_RATIO: u64 = 10;

/// 需求感知的**有效下载速率**(B/s)。
///
/// - `nominal_bps`：配置的下载限速（须 > 0）。
/// - `observed_ema_bps`：近 1h 实测聚合下行 EMA(B/s)；`None`=无实测（缓存冷）。
/// - `committed_bytes`：当前在途未下完字节（该下载器所有「正在下载」种的 remaining 之和）。
///
/// 规则：有实测**且** backlog 足够（`committed ≥ nominal×DEMAND_SECS`）→ `min(nominal, ema)`；
/// 否则 → `nominal`。空闲快盒（committed 小）永不被压低。
pub fn effective_dl_rate(nominal_bps: u64, observed_ema_bps: Option<f64>, committed_bytes: u64) -> u64 {
    let demand = nominal_bps.saturating_mul(DEMAND_SECS);
    match observed_ema_bps {
        Some(ema) if committed_bytes >= demand => (ema.max(0.0) as u64).min(nominal_bps),
        _ => nominal_bps,
    }
}

/// 下载器是否「明显下不动」（供告警用）：确有 backlog 但近 1h 实测吞吐 < 名义速率 1/`STUCK_RATIO`。
/// 用于向用户提示「该盒实测远低于配置、疑似网络/连接池问题」——autopt 只能少加种适配，治本须用户修网络。
pub fn is_throughput_starved(nominal_bps: u64, observed_ema_bps: Option<f64>, committed_bytes: u64) -> bool {
    let demand = nominal_bps.saturating_mul(DEMAND_SECS);
    match observed_ema_bps {
        Some(ema) => {
            committed_bytes >= demand && (ema.max(0.0) as u64).saturating_mul(STUCK_RATIO) < nominal_bps
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;
    const GIB: u64 = 1024 * MIB;

    #[test]
    fn idle_fast_box_keeps_nominal() {
        // 快盒空闲：committed≈0 → 不封顶，用名义速率（哪怕实测 EMA 当前为 0）。
        let nominal = 75 * MIB;
        assert_eq!(effective_dl_rate(nominal, Some(0.0), 0), nominal);
        assert_eq!(effective_dl_rate(nominal, Some(0.0), 100 * MIB), nominal); // 仍 < 75MiB×60
    }

    #[test]
    fn busy_fast_box_keeps_nominal_when_ema_high() {
        // 快盒满载：backlog 足够但实测≈名义 → min 仍是名义。
        let nominal = 75 * MIB;
        let ema = 74.0 * MIB as f64;
        assert_eq!(effective_dl_rate(nominal, Some(ema), 200 * GIB), ema as u64);
    }

    #[test]
    fn slow_box_with_backlog_clamped_to_measured() {
        // a60 场景：名义 30MiB/s，实测仅 ~300KiB/s，backlog 200GiB → 封顶到实测。
        let nominal = 30 * MIB;
        let ema = 300.0 * 1024.0; // 300 KiB/s
        let eff = effective_dl_rate(nominal, Some(ema), 200 * GIB);
        assert_eq!(eff, 300 * 1024);
        assert!(eff < nominal / 90); // 被大幅压低
    }

    #[test]
    fn cold_cache_falls_back_to_nominal() {
        let nominal = 30 * MIB;
        assert_eq!(effective_dl_rate(nominal, None, 200 * GIB), nominal);
    }

    #[test]
    fn starved_detection() {
        let nominal = 30 * MIB;
        // 慢盒+backlog → 饥饿
        assert!(is_throughput_starved(nominal, Some(300.0 * 1024.0), 200 * GIB));
        // 快盒空闲 → 非饥饿
        assert!(!is_throughput_starved(75 * MIB, Some(0.0), 0));
        // 有 backlog 但实测健康 → 非饥饿
        assert!(!is_throughput_starved(nominal, Some(20.0 * MIB as f64), 200 * GIB));
        // 缓存冷 → 不误报
        assert!(!is_throughput_starved(nominal, None, 200 * GIB));
    }
}
