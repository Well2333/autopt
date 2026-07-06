//! 付费种（非免费种，下载消耗下载量）的下载量/分享率保护策略（纯逻辑，可单测；CLAUDE.md §8）。
//!
//! 四条规则（用户 2026-07-01 定）：
//! 1. 开启付费下载时，加种前算「本种 + 已在管未下完付费种」预期下载量；若「当前下载量 + 2×预期」使
//!    分享率 < 设定值(min_ratio) → 不加。
//! 2. 被暂停的付费种：进度 <50% 直接删；≥50% 且「继续下载不使分享率 <1」→ 续下；否则每次回收按魔力评分删留。
//! 3. 存在被暂停的付费种 → 禁止一切付费种添加。
//! 4. 免费种永不暂停、强制下载（本模块只管付费种；规则4 由编排层守住现状，见 orchestrator）。
//!
//! 分享率 = 累计上传 U / 累计下载 D（账号全站口径，来自站点 profile UserStats）。加下载量抬高分母、压低 ratio。

/// 规则1 加种投影的安全余量系数（用户原话「2 倍预期下载量」）。
pub const PAID_ADD_SAFETY_FACTOR: f64 = 2.0;
/// 付费下载「保护分享率下限」的**软件强制地板**（用户 2026-07-06 定）：不论配置填多少
/// （包括 0=历史"不设下限"），生效值一律 ≥ 此值。配置值仅在高于地板时才有意义。
pub const PAID_MIN_RATIO_FLOOR: f64 = 2.0;

/// 生效的付费保护分享率下限 = max(配置值, 软件地板 2.0)。**绝不改写用户配置**，只在使用处钳制。
pub fn effective_paid_min_ratio(configured: f64) -> f64 {
    configured.max(PAID_MIN_RATIO_FLOOR)
}
/// 规则2「继续下载不使分享率低于」的硬下限（与加种门 min_ratio 刻意不同）。
pub const CONTINUE_RATIO_FLOOR: f64 = 1.0;
/// 规则2 低进度直接删除线（进度 < 此值即删）。
pub const LOW_PROGRESS_DELETE: f64 = 0.5;

/// 规则1：加入 `new_bytes` + 已在管未下完付费种剩余 `managed_paid_remaining` 后的**投影分享率**。
/// 悲观：假设这些下载量都会真实产生，并叠加 `PAID_ADD_SAFETY_FACTOR` 倍安全余量。
/// 分母 ≤0（下载量为 0 的新号）→ +∞（不因除零误拒）。
pub fn projected_add_ratio(
    uploaded: u64,
    downloaded: u64,
    new_bytes: u64,
    managed_paid_remaining: u64,
) -> f64 {
    let expected = new_bytes.saturating_add(managed_paid_remaining) as f64;
    let den = downloaded as f64 + PAID_ADD_SAFETY_FACTOR * expected;
    if den <= 0.0 {
        return f64::INFINITY;
    }
    uploaded as f64 / den
}

/// 规则1：是否允许添加该付费种。`min_ratio<=0`（未设下限）→ 恒允许；否则投影分享率须 ≥ min_ratio。
pub fn paid_add_allowed(
    uploaded: u64,
    downloaded: u64,
    new_bytes: u64,
    managed_paid_remaining: u64,
    min_ratio: f64,
) -> bool {
    if min_ratio <= 0.0 {
        return true;
    }
    projected_add_ratio(uploaded, downloaded, new_bytes, managed_paid_remaining) >= min_ratio
}

/// 规则1.5（用户 2026-07-06 定）：付费下载还须**上传冗余**达标——账号累计上传超出累计下载
/// `min_surplus_bytes` 以上（默认 100 GiB）才允许开启付费下载。冗余是分享率之外的**绝对量**
/// 安全垫：分享率高但基数小的新号（U=20G/D=2G，ratio=10）经不起一个大付费种的冲击。
pub fn paid_surplus_ok(uploaded: u64, downloaded: u64, min_surplus_bytes: u64) -> bool {
    if min_surplus_bytes == 0 {
        return true; // 未设冗余门 → 不启用
    }
    uploaded.saturating_sub(downloaded) > min_surplus_bytes
}

/// 是否为「被暂停的付费种」：非免费 且 已被限速停载(THROTTLED) 且 未下完。
/// `is_paid`/`throttled` 由调用方从原始 DlTorrent 的标签求（ManagedView 不含 tags/progress）。
pub fn is_paused_paid(is_paid: bool, throttled: bool, progress: f64) -> bool {
    is_paid && throttled && progress < 1.0
}

/// 规则2 对一个「被暂停付费种」的处置决策。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaidPausedDecision {
    /// 进度 < 50% → 直接删除（沉没成本低，早删止损）。
    DeleteLowProgress,
    /// 进度 ≥ 50% 且下完不会使分享率 < 1 → 解限继续下载。
    Resume,
    /// 其余 → 维持停载，交回收按魔力评分删/留（上传增长后下轮可能转 Resume）。
    EvaluateByScore,
}

/// 规则2 状态机：据进度 + 「下完后分享率是否 ≥1」决策。
/// 续下条件 `U/(D+剩余) ≥ 1` 用减法比较 `U ≥ D+剩余` 实现，避免除零/溢出。
pub fn decide_paused_paid(
    progress: f64,
    remaining_bytes: u64,
    uploaded: u64,
    downloaded: u64,
) -> PaidPausedDecision {
    if progress < LOW_PROGRESS_DELETE {
        return PaidPausedDecision::DeleteLowProgress;
    }
    // U/(D+剩余) ≥ CONTINUE_RATIO_FLOOR(=1.0) ⇔ U ≥ D+剩余。
    let den = downloaded as f64 + remaining_bytes as f64;
    if uploaded as f64 >= den * CONTINUE_RATIO_FLOOR {
        PaidPausedDecision::Resume
    } else {
        PaidPausedDecision::EvaluateByScore
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const GB: u64 = 1_073_741_824;

    #[test]
    fn projected_ratio_and_add_gate() {
        // U=1000G,D=100G,new=10G,managed=0 → den=100+2*10=120 → ≈8.33。
        let r = projected_add_ratio(1000 * GB, 100 * GB, 10 * GB, 0);
        assert!((r - 8.3333).abs() < 0.01);
        // managed=50G,new=0 → den=100+2*50=200 → 5.0。
        assert!((projected_add_ratio(1000 * GB, 100 * GB, 0, 50 * GB) - 5.0).abs() < 0.01);
        // 分母 0 → +∞。
        assert!(projected_add_ratio(0, 0, 0, 0).is_infinite());
        // min_ratio<=0 恒允许。
        assert!(paid_add_allowed(0, 999 * GB, 999 * GB, 0, 0.0));
        // 投影 8.33 < min_ratio 10 → 拒；< 5 → 允许。
        assert!(!paid_add_allowed(1000 * GB, 100 * GB, 10 * GB, 0, 10.0));
        assert!(paid_add_allowed(1000 * GB, 100 * GB, 10 * GB, 0, 5.0));
    }

    #[test]
    fn add_gate_needs_headroom_above_min_ratio() {
        // ratio 恰等 min_ratio 时，因 2× 系数投影后 < min_ratio → 加不进首个付费种（已知性质，非 bug）。
        // U=D*10（ratio=10），加 new=D 的付费种 → den=D+2D=3D → 投影=10D/3D≈3.33 < 10 → 拒。
        assert!(!paid_add_allowed(1000 * GB, 100 * GB, 100 * GB, 0, 10.0));
    }

    #[test]
    fn is_paused_paid_detects() {
        assert!(is_paused_paid(true, true, 0.6));
        assert!(!is_paused_paid(true, false, 0.6)); // 未限速
        assert!(!is_paused_paid(false, true, 0.6)); // 免费种
        assert!(!is_paused_paid(true, true, 1.0)); // 已下完
    }

    #[test]
    fn decide_paused_paid_cases() {
        // 进度 <50% → 删。
        assert_eq!(decide_paused_paid(0.3, 40 * GB, 999 * GB, 100 * GB), PaidPausedDecision::DeleteLowProgress);
        // ≥50% 且 U≥D+剩余(200≥100+40) → 续下。
        assert_eq!(decide_paused_paid(0.6, 40 * GB, 200 * GB, 100 * GB), PaidPausedDecision::Resume);
        // ≥50% 但 U<D+剩余(150<100+100) → 交回收评分。
        assert_eq!(decide_paused_paid(0.6, 100 * GB, 150 * GB, 100 * GB), PaidPausedDecision::EvaluateByScore);
        // 边界 progress=0.5(不 <0.5)、剩余 0、U=D → Resume(U≥D)。
        assert_eq!(decide_paused_paid(0.5, 0, 100 * GB, 100 * GB), PaidPausedDecision::Resume);
    }

    #[test]
    fn paid_min_ratio_floor_enforced() {
        // 配置低于 2（含 0=旧"不设下限"）→ 一律按 2 生效；高于 2 用配置值。
        assert_eq!(effective_paid_min_ratio(0.0), 2.0);
        assert_eq!(effective_paid_min_ratio(1.0), 2.0);
        assert_eq!(effective_paid_min_ratio(2.0), 2.0);
        assert_eq!(effective_paid_min_ratio(10.0), 10.0);
    }

    #[test]
    fn paid_surplus_gate() {
        // 冗余 = U-D 须 > 门槛（默认 100GiB 由配置传入）。
        assert!(paid_surplus_ok(300 * GB, 100 * GB, 100 * GB), "冗余 200G > 100G");
        assert!(!paid_surplus_ok(150 * GB, 100 * GB, 100 * GB), "冗余 50G 不够");
        assert!(!paid_surplus_ok(200 * GB, 100 * GB, 100 * GB), "恰等于门槛不放行(须严格大于)");
        // 高分享率但基数小的新号：ratio=10 也过不了冗余门（绝对量安全垫的意义）。
        assert!(!paid_surplus_ok(20 * GB, 2 * GB, 100 * GB));
        // D>U 不下溢。
        assert!(!paid_surplus_ok(10 * GB, 50 * GB, 100 * GB));
        // 门槛 0 = 未启用 → 恒过。
        assert!(paid_surplus_ok(0, 0, 0));
    }

    #[test]
    fn no_panic_on_zero_or_huge() {
        // D=0、剩余 0 不 panic。
        let _ = decide_paused_paid(0.6, 0, 0, 0);
        // 冷启动 U=0：U(0) >= D+剩余 恒假(除非 D+剩余=0)→ 不误 Resume。
        assert_eq!(decide_paused_paid(0.6, 10 * GB, 0, 10 * GB), PaidPausedDecision::EvaluateByScore);
        // TB 级无溢出。
        let _ = projected_add_ratio(9000 * GB, 5000 * GB, 2000 * GB, 3000 * GB);
    }
}
