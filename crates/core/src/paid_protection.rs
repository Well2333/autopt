//! 站点分享率保护。付费新增、在途与续下共用相同下限和账号总预算。

/// 规则1 加种投影的安全余量系数（用户原话「2 倍预期下载量」）。
pub const PAID_ADD_SAFETY_FACTOR: f64 = 2.0;
/// 付费下载「保护分享率下限」的**软件强制地板**（用户 2026-07-06 定）：不论配置填多少
/// （包括 0=历史"不设下限"），生效值一律 ≥ 此值。配置值仅在高于地板时才有意义。
pub const PAID_MIN_RATIO_FLOOR: f64 = 2.0;

/// 生效的付费保护分享率下限 = max(配置值, 软件地板 2.0)。**绝不改写用户配置**，只在使用处钳制。
pub fn effective_paid_min_ratio(configured: f64) -> f64 {
    configured.max(PAID_MIN_RATIO_FLOOR)
}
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

/// 只有账号快照和全下载器清单均可用，才可放行付费流量。
pub fn paid_transfer_allowed(
    enabled: bool,
    profile: Option<&crate::model::UserStats>,
    remaining: Option<u64>,
    min_ratio: f64,
    surplus_bytes: u64,
) -> bool {
    let (Some(p), Some(bytes)) = (profile, remaining) else {
        return false;
    };
    let floor = effective_paid_min_ratio(min_ratio);
    enabled
        && p.ratio >= floor
        && paid_surplus_ok(p.uploaded, p.downloaded, surplus_bytes)
        && paid_add_allowed(p.uploaded, p.downloaded, 0, bytes, floor)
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
    fn no_progress_override_or_per_downloader_budget() {
        let mut p = crate::model::UserStats {
            uploaded: 958 * GB,
            downloaded: 100 * GB,
            ratio: 9.58,
            bonus: 0.0,
        };
        assert!(!paid_transfer_allowed(true, Some(&p), Some(0), 10., 0));
        p.uploaded = 1100 * GB;
        p.ratio = 11.;
        assert!(paid_transfer_allowed(true, Some(&p), Some(5 * GB), 10., 0));
        assert!(!paid_transfer_allowed(
            true,
            Some(&p),
            Some(3 * GB + 3 * GB),
            10.,
            0
        ));
        assert!(!paid_transfer_allowed(false, Some(&p), Some(0), 10., 0));
        assert!(!paid_transfer_allowed(true, None, Some(0), 10., 0));
        assert!(!paid_transfer_allowed(true, Some(&p), None, 10., 0));
        assert!(!paid_transfer_allowed(
            true,
            Some(&p),
            Some(0),
            10.,
            1000 * GB
        ));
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
        assert!(
            paid_surplus_ok(300 * GB, 100 * GB, 100 * GB),
            "冗余 200G > 100G"
        );
        assert!(
            !paid_surplus_ok(150 * GB, 100 * GB, 100 * GB),
            "冗余 50G 不够"
        );
        assert!(
            !paid_surplus_ok(200 * GB, 100 * GB, 100 * GB),
            "恰等于门槛不放行(须严格大于)"
        );
        // 高分享率但基数小的新号：ratio=10 也过不了冗余门（绝对量安全垫的意义）。
        assert!(!paid_surplus_ok(20 * GB, 2 * GB, 100 * GB));
        // D>U 不下溢。
        assert!(!paid_surplus_ok(10 * GB, 50 * GB, 100 * GB));
        // 门槛 0 = 未启用 → 恒过。
        assert!(paid_surplus_ok(0, 0, 0));
    }

    #[test]
    fn no_panic_on_zero_or_huge() {
        // TB 级无溢出。
        let _ = projected_add_ratio(9000 * GB, 5000 * GB, 2000 * GB, 3000 * GB);
    }
}
