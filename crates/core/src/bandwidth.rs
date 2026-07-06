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

/// 「吞吐饥饿」的**绝对速度地板**(B/s)：实测聚合下行 ≥ 此值即不算「下不动」——不论名义限速多高。
/// 修复「名义限速远超盒子真实能力 → 结构性必然误报」：7MiB/s 的绝对吞吐对 PT 下载相当健康，
/// 不能因为用户把限速填成 75MiB/s 就判定生病。默认 5 MiB/s。
pub const STARVED_ABS_FLOOR_BPS: u64 = 5 * 1024 * 1024;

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

/// 下载器是否「明显下不动」（供告警用）：确有**可满足的** backlog（调用方应只传入「集群有源、
/// 物理上下得动」的在途量——0 源种的 remaining 不算需求，那是死种检测的事）、近 1h 平滑均速(EMA)
/// 低于名义速率 1/`STUCK_RATIO`、**且**低于绝对地板 `STARVED_ABS_FLOOR_BPS`。
/// 三条同时满足才告警——绝对地板防「限速填得越高越容易被判生病」的结构性误报。
pub fn is_throughput_starved(nominal_bps: u64, observed_ema_bps: Option<f64>, committed_bytes: u64) -> bool {
    let demand = nominal_bps.saturating_mul(DEMAND_SECS);
    match observed_ema_bps {
        Some(ema) => {
            let ema_u = ema.max(0.0) as u64;
            committed_bytes >= demand
                && ema_u < STARVED_ABS_FLOOR_BPS
                && ema_u.saturating_mul(STUCK_RATIO) < nominal_bps
        }
        None => false,
    }
}

/// 加种「字节预算」(可收纳的在途总量上限，字节)：`有效速率 × min(下完期限, 消化视界) × 0.8`。
///
/// - `deadline_secs`：免费/限免的下完期限；`None`（非免费/无限期免费）也**必须**受消化视界约束——
///   否则无限期免费(≈10 年)会把预算乘成天文数字、在途堆积数百 GiB（332GiB 积压事故的根源之一）。
/// - `horizon_secs`：消化视界（在途量最多囤「几小时能下完的量」，配置 `inflight_horizon_hours`）。
///
/// 预算回答的是「**多久消化得掉**」，不再只回答「免费到期前下得完吗」。
pub fn byte_budget(rate_bps: u64, deadline_secs: Option<i64>, horizon_secs: i64) -> u128 {
    const MARGIN_NUM: u128 = 8;
    const MARGIN_DEN: u128 = 10;
    let horizon = horizon_secs.max(0);
    let secs = match deadline_secs {
        Some(d) => d.max(0).min(horizon),
        None => horizon,
    };
    (rate_bps as u128) * (secs as u128) * MARGIN_NUM / MARGIN_DEN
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

    #[test]
    fn starved_abs_floor_prevents_high_nominal_false_alarm() {
        // 2026-07-05 误报复盘：名义 75MiB/s、实测 ~7MiB/s、在途 332GiB → 旧判据必报。
        // 7MiB/s ≥ 5MiB/s 绝对地板 → 吞吐健康，不算「下不动」。
        let nominal = 75 * MIB;
        assert!(!is_throughput_starved(nominal, Some(7148.0 * 1024.0), 332 * GIB));
        // 真慢（300KiB/s，低于地板+低于 1/10 名义）仍能报。
        assert!(is_throughput_starved(nominal, Some(300.0 * 1024.0), 332 * GIB));
    }

    #[test]
    fn byte_budget_clamps_to_horizon() {
        let rate = 10 * MIB;
        let h4 = 4 * 3600i64;
        // 期限短于视界 → 用期限。
        assert_eq!(byte_budget(rate, Some(3600), h4), (rate as u128) * 3600 * 8 / 10);
        // 期限远长于视界（如无限期免费≈10 年）→ 被视界封顶。
        assert_eq!(byte_budget(rate, Some(3650 * 86_400), h4), (rate as u128) * (h4 as u128) * 8 / 10);
        // 无期限（非免费候选）→ 同样受视界约束，不再无门。
        assert_eq!(byte_budget(rate, None, h4), (rate as u128) * (h4 as u128) * 8 / 10);
        // 负值防御。
        assert_eq!(byte_budget(rate, Some(-5), h4), 0);
        assert_eq!(byte_budget(rate, None, -1), 0);
    }
}
