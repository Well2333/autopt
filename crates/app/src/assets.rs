//! 通过 `Well2333/asset-mirror` + jsDelivr 拉取外部资源（cloudflared、自更新二进制等）。
//!
//! 不再把 cloudflared 嵌入单文件（瘦身）：首次需要时按当前平台从镜像下载到数据目录。
//! 下载流量是否走代理由 `network.scopes.update` 控制。

use crate::state::AppState;
use anyhow::Context;
use std::path::Path;

/// asset-mirror 的 jsDelivr 基址。cloudflared 走 `@main`（路径稳定、极少变动）；
/// 自更新二进制走带版本 tag 的路径（见 update 模块）。
pub const MIRROR_MAIN: &str = "https://cdn.jsdelivr.net/gh/Well2333/asset-mirror@main";

/// 当前平台标签（与 CI 产物/镜像命名一致）。`unknown` = 未覆盖平台。
pub fn platform_tag() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("windows", "x86_64") => "windows-x64",
        ("windows", "aarch64") => "windows-arm64",
        ("macos", "aarch64") => "macos-arm64",
        _ => "unknown",
    }
}

/// 可执行文件后缀（Windows `.exe`）。
pub fn exe_suffix() -> &'static str {
    if cfg!(windows) {
        ".exe"
    } else {
        ""
    }
}

fn cloudflared_url() -> String {
    format!("{MIRROR_MAIN}/cloudflared/{}{}", platform_tag(), exe_suffix())
}

/// 可执行文件是否在 PATH 上。
fn on_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths).any(|dir| dir.join(name).is_file())
}

/// 解析/获取 cloudflared 可执行文件：
/// 1) 环境变量 `AUTOPT_CLOUDFLARED`；2) 数据目录；3) 与本程序同目录；4) PATH(未知平台)；
/// 5) 以上都没有 → 从 asset-mirror 按平台下载到数据目录。
pub async fn ensure_cloudflared(state: &AppState) -> anyhow::Result<String> {
    if let Ok(p) = std::env::var("AUTOPT_CLOUDFLARED") {
        if Path::new(&p).exists() {
            return Ok(p);
        }
    }
    let name = format!("cloudflared{}", exe_suffix());
    let dest = state.data_dir.join(&name);
    if dest.exists() {
        return Ok(dest.to_string_lossy().into_owned());
    }
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sib = dir.join(&name);
            if sib.exists() {
                return Ok(sib.to_string_lossy().into_owned());
            }
        }
    }
    // PATH 上已有（如 Docker 镜像内置 /usr/local/bin/cloudflared）→ 用裸名交给 OS 解析。
    if on_path(&name) || platform_tag() == "unknown" {
        return Ok(name);
    }
    let url = cloudflared_url();
    state.log("info", format!("正在从镜像下载 cloudflared（{}）", platform_tag()));
    download(state, &url, &dest)
        .await
        .with_context(|| format!("下载 cloudflared 失败（{url}）"))?;
    Ok(dest.to_string_lossy().into_owned())
}

/// 下载 URL 到 `dest`（原子写 + Unix 置可执行位）。按 `update` 代理 scope 决定是否走代理。
pub async fn download(state: &AppState, url: &str, dest: &Path) -> anyhow::Result<()> {
    let client = http_client(state).await?;
    let bytes = client
        .get(url)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let tmp = dest.with_extension("download");
    std::fs::write(&tmp, &bytes).with_context(|| format!("写入 {}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755));
    }
    std::fs::rename(&tmp, dest).with_context(|| format!("重命名到 {}", dest.display()))?;
    Ok(())
}

/// 构造 reqwest 客户端，按 `update` 代理 scope 决定是否走代理。
pub async fn http_client(state: &AppState) -> anyhow::Result<reqwest::Client> {
    let cfg = state.config.read().await;
    let mut b = reqwest::Client::builder()
        .user_agent(concat!("autopt/", env!("CARGO_PKG_VERSION")));
    if let Some(p) = cfg.global.network.proxy_for("update") {
        b = b.proxy(reqwest::Proxy::all(p)?);
    }
    Ok(b.build()?)
}
