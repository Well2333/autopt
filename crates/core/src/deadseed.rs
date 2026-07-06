//! 死种检测（纯逻辑，可单测；CLAUDE.md §8）。
//!
//! **死种** = 加进下载器后长期下不动、下不完(=在站点看来 0 魔力、毫无意义)、白占容量的种(典型:无源/极慢的冷门大包)。
//! 用户规则:加种后连续 2h 零下载量,或加种以来平均下载速率过低(按下载速度/并发/大小算),或 tracker 无完整源 → 删。
//!
//! 设计要点(重启安全,绝不用内存计数):
//! - **计时一律用种子的加种时刻 `added_on`(下载器侧持久值,每轮重新读取)** → `age_secs = now - added_on`。
//!   重启后照样能算出种子已存在多久,识别不受本进程内存丢失影响。**不使用任何内存计数器**。
//! - 判死只是「够不够格删」;调用方(monitor)须先过**硬排除门**:未完成(progress<1)、非暂停/限速/受保护/排队校验、
//!   下载器健康(我方链路在下东西)。注意:**未完成种的上传量不作保留理由**——未下完=0 魔力,魔力种也不追求上传,
//!   下载途中顺带的少量上传毫无意义。
//! - 规则C(无完整源:seeders==0 且完整度<1 且最后见完整副本已久)最快最准;规则A(零下载)与体积无关最安全;
//!   规则B(过慢)按「加种以来平均下载速率 < ALPHA×公平份额」判,带余量防误删。

/// 死种判定参数(经验常量;后续可外置到 config/RecommendTuning)。
#[derive(Debug, Clone, Copy)]
pub struct DeadParams {
    /// 规则A:加种达此秒数仍「零下载」→ 死。默认 2h。
    pub w_zero_secs: i64,
    /// 规则B:开始判「过慢」的最小加种时长(秒)。默认 2h。
    pub w_slow_secs: i64,
    /// 规则B:期望进度达成率下限(无量纲)。加种以来实际进度 < ALPHA×期望进度 即判死。
    /// **本质=要求加种以来平均下载速率 ≥ ALPHA×公平份额速度**;给合理慢的大种留 1/ALPHA 倍余量防误删。默认 0.15。
    pub alpha: f64,
    /// 规则A:已下字节 ≤ 此值即视为「零下载」(容忍元数据/校验碎片)。默认 32 MiB。
    pub zero_eps_bytes: u64,
    /// 「正在推进」豁免的**动态**速率下限地板(B/s)。默认 128 KiB/s。
    /// 实际豁免阈值 = max(2×体积/24h, 此地板)——即须达到「约 12h 内下完本种」的速率才算真的在推进;
    /// 否则(超大种以龟速"假装在下")不予豁免,交规则判死,避免永远下不完还白占空间。
    pub trickle_floor_bps: u64,
    /// metaDL(抓元数据)阶段的宽限(加种秒),窗口内零速不判死。默认 30min。
    pub meta_grace_secs: i64,
    /// 规则C:无完整源(seeders==0 且完整度<1)持续达此秒数(以 seen_complete 或 age 衡量)→ 死。默认 1h。
    pub no_source_grace_secs: i64,
    /// 选种预筛:新种发布后 announce 宽限(墙钟秒),避免刚发布种站点瞬时读到 seeders=0 被误杀。默认 30min。
    pub fresh_grace_secs: i64,
    /// 选种预筛:享受 fresh 宽限的**体积上限**(字节)。超过此体积的 0 源新种**不豁免**——
    /// 实证:0 完整源阶段上传≈0、大种白下代价与体积成正比(133GiB 曾 0 源进场→2h 判死白干);
    /// 大种等 1~2 轮扫描(15~30min)确认真实做种者再收,热种跑不掉、死种不进门。默认 20 GiB。
    pub fresh_grace_max_bytes: u64,
    /// 规则D「低值闲置」起判的最小加种时长(秒)。比 A/B 的 2h 更长,给「长期」更强置信。默认 4h。
    pub w_idle_secs: i64,
    /// 规则D:完整度 < 此值才纳入「低值闲置」判定(用户要求 <2)。默认 2.0。
    pub avail_min_idle: f64,
    /// 规则D:累计上传 ≤ 此值视为「整生命周期从未有效上传」(与 zero_eps_bytes 对称,重启安全)。默认 32 MiB。
    pub up_eps_bytes: u64,
}

impl Default for DeadParams {
    fn default() -> Self {
        Self {
            w_zero_secs: 7_200,
            w_slow_secs: 7_200,
            alpha: 0.15,
            zero_eps_bytes: 33_554_432,
            trickle_floor_bps: 131_072,
            meta_grace_secs: 1_800,
            no_source_grace_secs: 3_600,
            fresh_grace_secs: 1_800,
            fresh_grace_max_bytes: 20 * 1_073_741_824,
            w_idle_secs: 14_400,
            avail_min_idle: 2.0,
            up_eps_bytes: 33_554_432,
        }
    }
}

/// 死种判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// 活种(或信息不足以判死)—— 保留。
    Alive,
    /// 规则C:tracker 报告无完整副本可用(完整度<1、无做种者)且已持续够久 —— 死(最快)。
    DeadNoSource,
    /// 规则A:加种够久仍零下载 —— 死。
    DeadZero,
    /// 规则B:加种够久且平均下载速率远低于公平份额期望 —— 死。
    DeadSlow,
    /// 规则D:未完成 + 长期 + 完整度<2 + 当下零上传 + 整生命周期从未有效上传 —— 低值闲置占坑,删。
    DeadIdleLowAvail,
}

impl Verdict {
    pub fn is_dead(&self) -> bool {
        !matches!(self, Verdict::Alive)
    }
    /// 供日志/审计的简短原因。
    pub fn reason(&self) -> &'static str {
        match self {
            Verdict::Alive => "alive",
            Verdict::DeadNoSource => "dead_no_complete_source",
            Verdict::DeadZero => "dead_zero_download",
            Verdict::DeadSlow => "dead_too_slow",
            Verdict::DeadIdleLowAvail => "dead_idle_low_avail",
        }
    }
}

/// tracker 汇报的 swarm 完整性信号(加种后由下载器提供)。
#[derive(Debug, Clone, Copy)]
pub struct SwarmInfo {
    /// 集群做种数(qBit num_complete / tracker seeders)。0=无完整做种者。
    pub seeders: u64,
    /// 完整度:连接到的 swarm 能拼出的完整副本比例(qBit availability)。<1.0=拼不出完整副本;负数=无有效读数。
    pub availability: f64,
    /// 距「最后见到完整副本」的秒数(由 seen_complete 换算);`None`=从未见过完整副本(或无读数)。
    pub seen_complete_age_secs: Option<i64>,
}

/// 死种判定。调用方须**先**做硬排除门(见模块注释),这里只据「加种时长×进度×速度×swarm」出裁决。
///
/// - `size`/`downloaded`:体积与已下字节(精确判零,优于 size×progress 浮点)。
/// - `progress`:完成比 0~1(用于「已完成→Alive」保险 + 规则B 达成率)。
/// - `age_secs`:**加种以来秒数 = now − added_on**(下载器持久值,重启安全)。≤0 视为无可信时钟 → Alive。
/// - `dlspeed`:当前瞬时下速 B/s。
/// - `state`:下载器态字符串(仅 metaDL 特判宽限)。
/// - `fair_bps`:公平份额速度 = dl_limit/(active+1);`None`=下载器未限速/未知 → 只判规则A/C。
/// - `swarm`:tracker 完整性信号(完整度+最后可见时间+做种数)。
#[allow(clippy::too_many_arguments)]
pub fn verdict(
    size: u64,
    downloaded: u64,
    uploaded: u64,
    progress: f64,
    age_secs: i64,
    dlspeed: u64,
    upspeed: u64,
    state: &str,
    fair_bps: Option<u64>,
    swarm: SwarmInfo,
    cfg: &DeadParams,
) -> Verdict {
    // 已完成 → 保留(做种中)。
    if progress >= 1.0 {
        return Verdict::Alive;
    }
    // 抓元数据宽限。
    if state == "metaDL" && age_secs >= 0 && age_secs < cfg.meta_grace_secs {
        return Verdict::Alive;
    }
    // 无可信加种时钟(added_on 未知)→ 不判(绝不误判)。
    if age_secs <= 0 {
        return Verdict::Alive;
    }
    // 正在推进 → 不删(边界正在恢复)。豁免阈值**动态**:须达到「约 12h 内下完本种」的速率(=2×体积/24h),
    // 或下限地板,取高者。避免超大种以龟速假装在下却永远下不完、逃过删除。
    let trickle_thresh = (size as f64 * 2.0 / 86_400.0).max(cfg.trickle_floor_bps as f64);
    if (dlspeed as f64) >= trickle_thresh {
        return Verdict::Alive;
    }
    // 规则C:无完整源(tracker 完整度<1 且无做种者)且已持续够久 —— 最快最准。
    // 完整度 ≥1(peers 合起来有全片)或有做种者 → 可完成,绝不据此判死。
    if swarm.seeders == 0 && swarm.availability >= 0.0 && swarm.availability < 1.0 {
        let stale = match swarm.seen_complete_age_secs {
            Some(age) => age >= cfg.no_source_grace_secs,
            None => age_secs >= cfg.no_source_grace_secs,
        };
        if stale {
            return Verdict::DeadNoSource;
        }
    }
    // 规则A:加种够久仍零下载(与体积无关、最安全)。
    if age_secs >= cfg.w_zero_secs && downloaded <= cfg.zero_eps_bytes {
        return Verdict::DeadZero;
    }
    // 规则B:加种够久且「加种以来平均下载速率」远低于公平份额期望。
    // expected_frac = min(1, 公平份额×加种时长/体积)(此刻本该达到的完成比);实际 progress < ALPHA×expected → 死。
    // 等价于:平均下载速率(downloaded/age) < ALPHA×公平份额。对近完成的大种(expected→1)门槛=ALPHA,不误伤。
    if let Some(v) = fair_bps {
        if v > 0 && size > 0 && age_secs >= cfg.w_slow_secs {
            let expected_frac = ((v as f64) * (age_secs as f64) / (size as f64)).min(1.0);
            if progress < cfg.alpha * expected_frac {
                return Verdict::DeadSlow;
            }
        }
    }
    // 规则D「低值闲置」(最宽的兜底):到此已保证 未完成(progress<1 早返回)、未在有效推进(trickle 早返回)、
    // 已下过一些(过 A)、进度相对公平份额尚可(过 B)、seeders>0 或 avail∈[1,2)(过 C)。
    // 再叠加:长期(加种≥w_idle)+ 完整度<2(低值 swarm)+ 当下零上传 + 整生命周期从未有效上传(重启安全)
    // → 既不下、又不传、又低可用、又从没产出过,纯占坑,删。四条 AND 硬门共同兜底防误删。
    if age_secs >= cfg.w_idle_secs
        && swarm.availability >= 0.0
        && swarm.availability < cfg.avail_min_idle
        && upspeed == 0
        && uploaded <= cfg.up_eps_bytes
    {
        return Verdict::DeadIdleLowAvail;
    }
    Verdict::Alive
}

/// 选种预筛:搜索期即可判「下不动」的种 —— 集群无完整源(seeders==0)→ 永远拿不到全量 → 不加。
/// 新**小**种给 announce 宽限(发布者刚 announce 时站点数据可能瞬时读到 0);**大种不享受宽限**
/// (超过 `fresh_grace_max_bytes` 的 0 源种不论多新一律不加,等下轮扫描确认真实源——
/// 实证:0 源阶段上传≈0,赌错一次白下几十上百 GiB,而等 15 分钟的代价 <5%)。
/// **仅对能提供可信 seeders 的站点启用**(调用方保证;如 m-team 搜索恒返回真实 seeders;
/// 注:m-team 的 lastSeederAction 实测大量为 null 不可靠,故预筛只用 seeders)。
/// 绝不用低-非零 seeders(1~3)判死 —— 那正是优质上传种形态,会误杀。
pub fn undownloadable_on_search(seeders: u64, age_secs: i64, size_bytes: u64, cfg: &DeadParams) -> bool {
    if seeders > 0 {
        return false;
    }
    size_bytes > cfg.fresh_grace_max_bytes || age_secs >= cfg.fresh_grace_secs
}

#[cfg(test)]
mod tests {
    use super::*;
    const GB: u64 = 1_073_741_824;
    const MIB: u64 = 1_048_576;
    fn cfg() -> DeadParams {
        DeadParams::default()
    }
    /// 有完整源(不触发规则C)的 swarm:多做种者、完整度≥1、刚见过完整副本。
    fn healthy_swarm() -> SwarmInfo {
        SwarmInfo { seeders: 50, availability: 2.0, seen_complete_age_secs: Some(0) }
    }
    fn no_source(seen_age: Option<i64>) -> SwarmInfo {
        SwarmInfo { seeders: 0, availability: 0.4, seen_complete_age_secs: seen_age }
    }
    /// 测试助手:uploaded=0、upspeed=0(A/B/C 用例不涉及上传)。规则D 用例直接调 verdict。
    #[allow(clippy::too_many_arguments)]
    fn v(size: u64, dl: u64, prog: f64, age: i64, dls: u64, st: &str, fair: Option<u64>, sw: SwarmInfo) -> Verdict {
        verdict(size, dl, 0, prog, age, dls, 0, st, fair, sw, &cfg())
    }

    #[test]
    fn dead_no_source_when_incomplete_swarm_stale() {
        assert_eq!(v(300 * GB, 5 * GB, 0.016, 7_200, 0, "downloading", None, no_source(Some(7_200))), Verdict::DeadNoSource);
        assert_eq!(v(300 * GB, 5 * GB, 0.016, 7_200, 0, "downloading", None, no_source(None)), Verdict::DeadNoSource);
    }

    #[test]
    fn alive_when_source_exists_or_grace() {
        assert_eq!(v(300 * GB, 5 * GB, 0.016, 7_200, 0, "downloading", None, healthy_swarm()), Verdict::Alive);
        let full_avail = SwarmInfo { seeders: 0, availability: 1.0, seen_complete_age_secs: Some(99_999) };
        assert_eq!(v(300 * GB, 5 * GB, 0.016, 7_200, 0, "downloading", None, full_avail), Verdict::Alive);
        assert_eq!(v(300 * GB, 5 * GB, 0.016, 7_200, 0, "downloading", None, no_source(Some(600))), Verdict::Alive);
        assert_eq!(v(300 * GB, 5 * GB, 0.016, 1_800, 0, "downloading", None, no_source(None)), Verdict::Alive);
    }

    #[test]
    fn dead_zero_after_2h_no_download() {
        assert_eq!(v(300 * GB, 0, 0.0, 10_800, 0, "downloading", None, healthy_swarm()), Verdict::DeadZero);
        assert_eq!(v(300 * GB, 10 * MIB, 0.00003, 10_800, 0, "downloading", None, healthy_swarm()), Verdict::DeadZero);
    }

    #[test]
    fn alive_before_2h_or_when_downloading() {
        assert_eq!(v(300 * GB, 0, 0.0, 3_600, 0, "downloading", None, healthy_swarm()), Verdict::Alive);
        assert_eq!(v(300 * GB, 100 * MIB, 0.0003, 10_800, 0, "downloading", None, healthy_swarm()), Verdict::Alive);
        assert_eq!(v(300 * GB, 0, 0.0, 10_800, 8 * MIB, "downloading", None, no_source(None)), Verdict::Alive);
    }

    #[test]
    fn dynamic_trickle_scales_with_size() {
        assert_eq!(v(300 * GB, 5 * GB, 0.016, 10_800, 200 * 1024, "downloading", None, no_source(None)), Verdict::DeadNoSource);
        assert_eq!(v(5 * GB, 0, 0.0, 10_800, 150 * 1024, "downloading", None, no_source(None)), Verdict::Alive);
    }

    #[test]
    fn dead_slow_below_expected_rate() {
        let dl = (0.02 * (3 * GB) as f64) as u64;
        assert_eq!(v(3 * GB, dl, 0.02, 7_200, 0, "downloading", Some(10 * MIB), healthy_swarm()), Verdict::DeadSlow);
    }

    #[test]
    fn alive_reasonably_progressing() {
        let dl = (0.5 * (3 * GB) as f64) as u64;
        assert_eq!(v(3 * GB, dl, 0.5, 7_200, 0, "downloading", Some(10 * MIB), healthy_swarm()), Verdict::Alive);
        assert_eq!(v(300 * GB, 30 * GB, 0.1, 7_200, 0, "downloading", Some(10 * MIB), healthy_swarm()), Verdict::Alive);
    }

    #[test]
    fn slow_needs_min_age() {
        assert_eq!(v(300 * GB, 100 * MIB, 0.0003, 3_600, 0, "downloading", Some(10 * MIB), healthy_swarm()), Verdict::Alive);
    }

    #[test]
    fn completed_and_meta_and_noclock_are_alive() {
        assert_eq!(v(GB, GB, 1.0, 99_999, 0, "uploading", None, no_source(None)), Verdict::Alive);
        assert_eq!(v(300 * GB, 0, 0.0, 600, 0, "metaDL", None, no_source(None)), Verdict::Alive);
        assert_eq!(v(300 * GB, 0, 0.0, 0, 0, "downloading", None, no_source(None)), Verdict::Alive);
    }

    #[test]
    fn rule_d_idle_low_avail() {
        // 规则D:未完成、已下50%(过A)、无fair(过B)、seeders=1 avail=1.5(过C)、加种5h、零上传、累计零上传、零下速 → 删。
        let low = SwarmInfo { seeders: 1, availability: 1.5, seen_complete_age_secs: Some(0) };
        assert_eq!(verdict(300 * GB, 150 * GB, 0, 0.5, 18_000, 0, 0, "downloading", None, low, &cfg()), Verdict::DeadIdleLowAvail);
        // 在上传(upspeed>0)→ Alive。
        assert_eq!(verdict(300 * GB, 150 * GB, 0, 0.5, 18_000, 0, 5000, "downloading", None, low, &cfg()), Verdict::Alive);
        // 上传过(累计>32MiB)→ Alive。
        assert_eq!(verdict(300 * GB, 150 * GB, 100 * MIB, 0.5, 18_000, 0, 0, "downloading", None, low, &cfg()), Verdict::Alive);
        // 完整度达标(2.0 不 <2)→ Alive。
        let ok = SwarmInfo { seeders: 1, availability: 2.0, seen_complete_age_secs: Some(0) };
        assert_eq!(verdict(300 * GB, 150 * GB, 0, 0.5, 18_000, 0, 0, "downloading", None, ok, &cfg()), Verdict::Alive);
        // 未到闲置窗口(3h<4h)→ Alive。
        assert_eq!(verdict(300 * GB, 150 * GB, 0, 0.5, 10_800, 0, 0, "downloading", None, low, &cfg()), Verdict::Alive);
        // 无完整度读数(avail=-1)→ Alive。
        let na = SwarmInfo { seeders: 1, availability: -1.0, seen_complete_age_secs: None };
        assert_eq!(verdict(300 * GB, 150 * GB, 0, 0.5, 18_000, 0, 0, "downloading", None, na, &cfg()), Verdict::Alive);
        // 完成种永不死(progress=1、低avail、零上传)→ Alive(点③保护)。
        assert_eq!(verdict(300 * GB, 300 * GB, 0, 1.0, 18_000, 0, 0, "uploading", None, low, &cfg()), Verdict::Alive);
        // 规则A 优先于 D(零下载 age3h)→ DeadZero。
        assert_eq!(verdict(300 * GB, 0, 0, 0.0, 18_000, 0, 0, "downloading", None, low, &cfg()), Verdict::DeadZero);
    }

    #[test]
    fn undownloadable_only_zero_seeders_after_grace() {
        let c = cfg();
        assert!(undownloadable_on_search(0, 3600, GB, &c));
        assert!(!undownloadable_on_search(0, 600, GB, &c), "小种 fresh 宽限内放行");
        assert!(!undownloadable_on_search(1, 999_999, GB, &c));
        assert!(!undownloadable_on_search(3, 999_999, GB, &c));
    }

    #[test]
    fn undownloadable_big_torrent_no_fresh_grace() {
        let c = cfg();
        // 大种(>20GiB)0 源:不论多新一律拦(等下轮确认真实源)——133GiB BDMV 白下事故的直接修复。
        assert!(undownloadable_on_search(0, 60, 133 * GB, &c), "0 源大新种不享受宽限");
        assert!(undownloadable_on_search(0, 0, 21 * GB, &c), "刚过体积线即拦");
        // 恰在体积线内的小种仍享受宽限。
        assert!(!undownloadable_on_search(0, 60, 20 * GB, &c));
        // 有源的大新种照常放行。
        assert!(!undownloadable_on_search(1, 60, 133 * GB, &c));
    }
}
