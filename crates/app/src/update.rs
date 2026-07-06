//! 更新检测 + 一键自更新（GitHub release 检测 + asset-mirror/jsDelivr 下载 + 原地替换 + 重启）。

use crate::assets::{self, exe_suffix, platform_tag, MIRROR_MAIN};
use crate::state::AppState;
use anyhow::Context;
use serde::Serialize;

/// 发布仓库（用于检测最新版本）。
pub const REPO: &str = "well2333/autopt";

/// 更新状态（供 `/api/meta` 与 WebUI 提示）。
#[derive(Debug, Clone, Serialize, Default)]
pub struct UpdateStatus {
    pub current: String,
    pub latest: Option<String>,
    pub available: bool,
    pub checked_at: i64,
    pub error: Option<String>,
}

/// 当前版本（构建期注入）。
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// 查 GitHub 最新 release，与当前版本比较。
pub async fn check(state: &AppState) -> UpdateStatus {
    let current = current_version().to_string();
    let mut status = UpdateStatus {
        current: current.clone(),
        checked_at: crate::util::now_secs(),
        ..Default::default()
    };
    match latest_tag(state).await {
        Ok(tag) => {
            let latest = tag.trim_start_matches('v').to_string();
            status.available = is_newer(&latest, &current);
            status.latest = Some(latest);
        }
        Err(e) => status.error = Some(e.to_string()),
    }
    status
}

async fn latest_tag(state: &AppState) -> anyhow::Result<String> {
    let client = assets::http_client(state).await?;
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let v: serde_json::Value = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    v.get("tag_name")
        .and_then(|t| t.as_str())
        .map(|s| s.to_string())
        .context("release 响应无 tag_name")
}

fn is_newer(latest: &str, current: &str) -> bool {
    match (
        semver::Version::parse(latest),
        semver::Version::parse(current),
    ) {
        (Ok(l), Ok(c)) => l > c,
        _ => false,
    }
}

/// 自更新：下载对应平台二进制 → 原地替换当前可执行文件 → 重启。
pub async fn apply(state: &AppState) -> anyhow::Result<()> {
    if platform_tag() == "unknown" {
        anyhow::bail!("当前平台不支持自更新");
    }
    let latest = match state.update_status.read().await.latest.clone() {
        Some(v) => v,
        None => check(state).await.latest.context("无法确定最新版本")?,
    };
    let url = format!(
        "{MIRROR_MAIN}/autopt/v{latest}/autopt-{}{}",
        platform_tag(),
        exe_suffix()
    );
    let tmp = state
        .data_dir
        .join(format!("autopt-update-{latest}{}", exe_suffix()));
    state.log("info", format!("正在下载更新 v{latest} …"));
    assets::download(state, &url, &tmp)
        .await
        .context("下载更新失败")?;
    // 完整性校验：替换运行中二进制前确认下载产物确为可执行文件（防 CDN 返回错误页/截断包把自身刷成砖）。
    if let Err(e) = validate_binary(&tmp) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).context("更新文件校验未通过，已放弃替换");
    }
    // 原地替换（Windows 由 self-replace 处理"替换运行中 exe"的改名技巧）。
    self_replace::self_replace(&tmp).context("替换可执行文件失败")?;
    let _ = std::fs::remove_file(&tmp);
    state.log("warn", format!("已更新到 v{latest}，即将重启 …"));
    // 拉起新进程后退出当前进程；新进程启动时对端口做重试绑定（见 main）。
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe).spawn();
        }
        std::process::exit(0);
    });
    Ok(())
}

/// 替换前校验下载产物确为可执行文件：体积合理 + 文件头魔数匹配（ELF/PE/Mach-O）。
/// 不是加密校验(需发布侧提供 checksum)，但能挡住最常见的「CDN 返回 HTML 错误页 / 截断包」导致刷砖。
fn validate_binary(path: &std::path::Path) -> anyhow::Result<()> {
    use std::io::Read;
    let len = std::fs::metadata(path)?.len();
    // 真实 autopt 二进制为数 MB；远小于此多半是错误响应或截断。
    if len < 1_000_000 {
        anyhow::bail!("更新文件过小（{len} 字节），疑似下载错误或非二进制响应");
    }
    let mut magic = [0u8; 4];
    std::fs::File::open(path)?.read_exact(&mut magic)?;
    let is_exec = magic == [0x7f, b'E', b'L', b'F']        // ELF (Linux)
        || magic[..2] == [b'M', b'Z']                       // PE (Windows)
        || magic == [0xcf, 0xfa, 0xed, 0xfe]                // Mach-O 64 LE (macOS)
        || magic == [0xfe, 0xed, 0xfa, 0xcf];               // Mach-O 64 BE
    if !is_exec {
        anyhow::bail!("更新文件头非可执行格式（{magic:02x?}），疑似错误响应");
    }
    Ok(())
}

/// 后台周期检测（cron 驱动，默认每 6 小时；仅 auto_check 开启时）。（G1：定时任务一律 cron。）
pub fn spawn(state: AppState) {
    tokio::spawn(async move {
        loop {
            let cron = {
                let g = &state.config.read().await.global.update;
                g.auto_check.then(|| g.check_cron.clone())
            };
            match cron {
                Some(expr) if crate::cronutil::is_valid(&expr) => {
                    let s = check(&state).await;
                    if s.available {
                        state.log(
                            "info",
                            format!(
                                "发现新版本 v{}（当前 v{}）",
                                s.latest.clone().unwrap_or_default(),
                                s.current
                            ),
                        );
                    }
                    *state.update_status.write().await = s;
                    tokio::time::sleep(crate::cronutil::sleep_dur(&expr, crate::util::now_secs(), 6 * 3600)).await;
                }
                // 关闭 / cron 非法：低频轮询等待开启。
                _ => tokio::time::sleep(std::time::Duration::from_secs(600)).await,
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn semver_compare() {
        assert!(is_newer("0.2.0", "0.1.0"));
        assert!(is_newer("1.0.0", "0.9.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }
}
