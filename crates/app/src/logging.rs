//! 文件日志：`tracing` → logroller（本地时区每日轮转 + xz 压缩 + 留存）+ stdout。
//!
//! 文件名采用 logroller 0.1.12 的 strftime 模板 `%Y-%m-%d.log`（issue #19）：活跃文件即
//! `2026-07-01.log`，次日滚动为 `2026-07-02.log`、旧文件压成 `2026-07-01.log.xz`，
//! 文件名按日期升序天然可排序（取代旧的 `autopt.log.2026-07-01` 后缀式命名）。
//!
//! 应用内所有 `state.log()` 与 `tracing::*` 统一经此落盘并广播给 WebUI 实时流。

use crate::config::LoggingConfig;
use logroller::{Compression, LogRollerBuilder, Rotation, RotationAge, TimeZone};
use std::path::Path;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter, Layer};

/// 初始化日志：stdout + 文件(logroller)。返回的 `WorkerGuard` 必须在 `main` 里持有到进程结束，
/// 否则后台写入线程提前退出会丢日志。
pub fn init(data_dir: &Path, cfg: &LoggingConfig) -> anyhow::Result<WorkerGuard> {
    let dir = data_dir.join("logs");
    std::fs::create_dir_all(&dir).ok();

    // `%Y-%m-%d.log` 模板 → 活跃文件直接为「日期.log」（logroller 0.1.12，#19）。
    let mut builder = LogRollerBuilder::new(dir.as_path(), Path::new("%Y-%m-%d.log"))
        .rotation(Rotation::AgeBased(RotationAge::Daily))
        .time_zone(parse_tz(&cfg.timezone))
        .max_keep_files(cfg.keep_files.max(1));
    builder = match cfg.compression.to_lowercase().as_str() {
        "none" => builder,
        "gzip" => builder.compression(Compression::Gzip),
        _ => builder.compression(Compression::XZ(cfg.xz_level.min(9))),
    };
    let roller = builder
        .build()
        .map_err(|e| anyhow::anyhow!("日志轮转器初始化失败: {e}"))?;
    let (file_writer, guard) = tracing_appender::non_blocking(roller);

    let level = cfg.level.to_lowercase();
    let filter = move || {
        EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| EnvFilter::new(format!("{level},autopt={level}")))
    };

    let file_layer = fmt::layer()
        .with_ansi(false)
        .with_writer(file_writer)
        .with_filter(filter());
    let stdout_layer = fmt::layer()
        .with_writer(std::io::stdout)
        .with_filter(filter());

    tracing_subscriber::registry()
        .with(file_layer)
        .with(stdout_layer)
        .init();
    Ok(guard)
}

/// 解析时区配置：`local`（默认）/`utc`/固定偏移 `+HH:MM`、`-HH:MM`。
fn parse_tz(s: &str) -> TimeZone {
    let s = s.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("local") {
        return TimeZone::Local;
    }
    if s.eq_ignore_ascii_case("utc") {
        return TimeZone::UTC;
    }
    parse_offset(s).map(TimeZone::Fix).unwrap_or(TimeZone::Local)
}

fn parse_offset(s: &str) -> Option<chrono::FixedOffset> {
    let (sign, rest) = match s.chars().next()? {
        '+' => (1, &s[1..]),
        '-' => (-1, &s[1..]),
        _ => return None,
    };
    let mut parts = rest.split(':');
    let h: i32 = parts.next()?.parse().ok()?;
    let m: i32 = parts.next().unwrap_or("0").parse().ok()?;
    chrono::FixedOffset::east_opt(sign * (h * 3600 + m * 60))
}
