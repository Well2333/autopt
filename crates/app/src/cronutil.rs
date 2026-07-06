//! cron 解析与「下一次触发」计算 + 友好预设（spec §7）。
//!
//! 采用 6 段 cron（秒 分 时 日 月 周）。WebUI 预设 UI 底层生成这些表达式。

use chrono::{TimeZone, Utc};
use cron::Schedule;
use std::str::FromStr;

/// 校验 cron 表达式是否合法。
pub fn is_valid(expr: &str) -> bool {
    Schedule::from_str(expr.trim()).is_ok()
}

/// 给定 unix 秒，返回该 cron 在其之后的下一次触发（unix 秒）。非法/无未来则 None。
pub fn next_after(expr: &str, after_unix: i64) -> Option<i64> {
    let sched = Schedule::from_str(expr.trim()).ok()?;
    let after = Utc.timestamp_opt(after_unix, 0).single()?;
    sched.after(&after).next().map(|dt| dt.timestamp())
}

/// 从 `now` 起算到 `expr` 下一次触发的等待时长；cron 非法/无未来时回退 `fallback_secs`。
/// 供各周期后台任务把「固定 sleep」替换为「睡到下一个 cron 触发点」（G1：定时任务一律 cron 驱动）。
pub fn sleep_dur(expr: &str, now: i64, fallback_secs: u64) -> std::time::Duration {
    match next_after(expr, now) {
        Some(n) if n > now => std::time::Duration::from_secs((n - now) as u64),
        _ => std::time::Duration::from_secs(fallback_secs),
    }
}

// ---- 友好预设 → cron（6 段：秒 分 时 日 月 周）----

#[allow(dead_code)]
pub fn every_minutes(n: u32) -> String {
    format!("0 */{} * * * *", n.max(1))
}
#[allow(dead_code)]
pub fn every_hours(n: u32) -> String {
    format!("0 0 */{} * * *", n.max(1))
}
#[allow(dead_code)]
pub fn daily_at(hour: u32, min: u32) -> String {
    format!("0 {} {} * * *", min.min(59), hour.min(23))
}
#[allow(dead_code)]
pub fn hourly_at(min: u32) -> String {
    format!("0 {} * * * *", min.min(59))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validity() {
        assert!(is_valid("0 */15 * * * *"));
        assert!(is_valid(&every_minutes(30)));
        assert!(is_valid(&every_hours(2)));
        assert!(is_valid(&daily_at(3, 30)));
        assert!(is_valid(&hourly_at(5)));
        assert!(!is_valid("not a cron"));
        assert!(!is_valid(""));
    }

    #[test]
    fn next_is_in_future() {
        // 每分钟第 0 秒
        let n = next_after("0 * * * * *", 1_000_000).unwrap();
        assert!(n > 1_000_000);
        assert!(n <= 1_000_000 + 60);
    }

    #[test]
    fn daily_preset_next() {
        // 每天 03:30:00；从某个 00:00 起算，下一次应是当天/次日 03:30
        let expr = daily_at(3, 30);
        let n = next_after(&expr, 1_700_000_000).unwrap();
        assert!(n > 1_700_000_000);
    }

    #[test]
    fn invalid_returns_none() {
        assert!(next_after("garbage", 0).is_none());
    }
}
