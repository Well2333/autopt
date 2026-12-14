//! autopt 应用入口：装配配置/状态/编排/HTTP，并提供 WebUI 静态资源。

mod assets;
mod cache;
mod config;
mod cronutil;
mod embed;
mod events;
mod http;
mod logging;
mod notify_manager;
mod obs;
mod observe;
mod orchestrator;
mod recommend;
mod schema;
mod state;
mod telegram;
mod update;
mod util;

use std::sync::Arc;

use config::{AccountConfig, Config, DownloaderConfig, FileOptimize, ReclaimStrategy};
use orchestrator::Orchestrator;
use state::AppState;
use tower_http::services::{ServeDir, ServeFile};

/// serde 默认值助手。
pub fn config_true() -> bool {
    true
}

/// 生成 40 位字母数字访问令牌。
fn gen_api_token() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..40)
        .map(|_| {
            let n = rng.gen_range(0..62);
            match n {
                0..=9 => (b'0' + n) as char,
                10..=35 => (b'a' + n - 10) as char,
                _ => (b'A' + n - 36) as char,
            }
        })
        .collect()
}

const ONE_TIB: u64 = 1_099_511_627_776;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let data_dir = std::env::var("AUTOPT_DATA_DIR").unwrap_or_else(|_| "data".into());
    std::fs::create_dir_all(&data_dir).ok();
    let data_path = std::path::PathBuf::from(&data_dir);

    let mut cfg = config::load_config(&data_path)?;

    // 访问令牌：空则自动生成并写回 config.yaml（首次启动 / 旧配置升级）。
    // 所有 /api/* 须携带它，保护无认证暴露（局域网 / 浏览器 CSRF）。
    let token_generated = cfg.global.api_token.trim().is_empty();
    if token_generated {
        cfg.global.api_token = gen_api_token();
        config::save_config(&data_path, &cfg)?;
    }

    // 初始化日志（tracing → logroller 文件 + stdout）；guard 须存活到进程结束。
    let _log_guard = logging::init(&data_path, &cfg.global.logging)?;
    if token_generated {
        tracing::warn!(
            "已生成 WebUI 访问令牌（已写入 data/config.yaml 的 global.api_token）：{}",
            cfg.global.api_token
        );
        tracing::warn!("首次打开 WebUI 时需输入此令牌；如需更换可在配置里改 api_token 或删除后重启自动重生成。");
    }

    let obs = obs::ObsStore::open_if_enabled(&data_path, cfg.global.observation.enabled).await?;
    let state = AppState::new(cfg, obs, data_path).await?;

    bootstrap_from_env(&state).await?;
    if let Err(e) = state.rebuild_clients().await {
        tracing::warn!("初始化客户端失败: {e}");
    }
    state.rebuild_notifiers().await;

    let orch = Arc::new(Orchestrator::new(state.clone()));
    orch.clone().spawn();
    cache::spawn(state.clone());
    cache::spawn_profiles(state.clone());
    observe::spawn(state.clone());
    notify_manager::spawn(state.clone());
    notify_manager::spawn_summary(state.clone());
    update::spawn(state.clone());
    state.log("info", "autopt 启动完成");

    // 默认用嵌入二进制的前端；设 AUTOPT_WEB_DIR 则从磁盘提供（开发热更）。
    let mut app = http::router(state.clone());
    app = match std::env::var("AUTOPT_WEB_DIR") {
        Ok(web_dir) => {
            let index = format!("{web_dir}/index.html");
            app.fallback_service(ServeDir::new(&web_dir).fallback(ServeFile::new(index)))
        }
        Err(_) => app.fallback(embed::static_handler),
    };
    // 不再用 permissive CORS：WebUI 与 API 同源，无需跨域；permissive 会让任意网站向本服务发请求（CSRF）。

    // 默认监听 127.0.0.1（仅本机；经 SSH 端口转发 / cloudflared 访问均走 localhost，不受影响），
    // 降低局域网暴露面；容器内需对外可达时用 AUTOPT_ADDR=0.0.0.0:18723 覆盖（Dockerfile 已设）。
    // 端口 18723 为注册端口段，避开 3000/5000/8000/8080/8888/9000 等常用端口及 Linux 临时端口段。
    let addr = std::env::var("AUTOPT_ADDR").unwrap_or_else(|_| "127.0.0.1:18723".into());
    // 端口绑定重试：自更新重启时旧进程可能尚未完全释放端口，短暂重试避免接力失败。
    let listener = bind_with_retry(&addr).await?;
    tracing::info!("autopt listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

/// 绑定监听端口，遇 AddrInUse 时短暂重试（最多约 10s），便于自更新平滑接力。
async fn bind_with_retry(addr: &str) -> anyhow::Result<tokio::net::TcpListener> {
    for attempt in 0..20 {
        match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && attempt < 19 => {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            Err(e) => return Err(e.into()),
        }
    }
    unreachable!()
}

/// 联调便利：若无账号且 env 提供凭据，播种「1 账号 + 1 下载器」（v2 结构）。
/// 旧版 v1 配置会因结构不兼容被忽略为空——即「不迁移、重头配」。
async fn bootstrap_from_env(st: &AppState) -> anyhow::Result<()> {
    let mut cfg: Config = st.config.read().await.clone();
    if !cfg.accounts.is_empty() {
        return Ok(());
    }
    let (Ok(key), Ok(url), Ok(user), Ok(pass)) = (
        std::env::var("MTEAM_API_KEY"),
        std::env::var("QBIT_URL"),
        std::env::var("QBIT_USER"),
        std::env::var("QBIT_PASS"),
    ) else {
        return Ok(());
    };
    if key.trim().is_empty() {
        return Ok(());
    }
    let cap = std::env::var("AUTOPT_CAP_BYTES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(ONE_TIB);

    let mut acct = AccountConfig {
        id: "mteam".into(),
        kind: "mteam".into(),
        api_key: key.trim().to_string(),
        scan_cron: None,
        deep_scan_cron: None,
        reclaim_cron: None,
        monitor_cron: None,
        upload_rules: Default::default(),
        bonus_rules: Default::default(),
        retention_rules: Default::default(),
        min_seed_secs: None,
        hnr_target_ratio: None,
        allow_break_hnr: false,
        allow_paid_download: false,
        paid_min_ratio: 0.0,
        paid_min_surplus_gb: 100.0,
        upload_share: 50,
        recommend_strictness: 50,
        auto_tune: true,
        max_add_per_cycle: 5,
        enabled: true,
        include_adult: false,
        downloaders: vec![],
    };
    acct.downloaders.push(DownloaderConfig {
        id: "qbit".into(),
        kind: "qbittorrent".into(),
        url,
        username: user,
        password: pass,
        capacity_cap: Some(cap),
        save_path: None,
        category: None,
        management_scope: Default::default(),
        weight: 1.0,
        extra_buffer_bytes: 0,
        reclaim_strategy: ReclaimStrategy::Passive,
        preference: Default::default(),
        paused_on_add: true,
        force_seed_top_n: 0,
        force_seed_upload_limit_bps: 0,
        prune_out_of_slot_regulars: true,
        max_managed_torrents: None,
        upload_idle_secs: 21600,
        upload_max_idle_secs: 172800,
        upload_probe_secs: 900,
        bonus_min_gain_hourly: 0.02,
        file_optimize: FileOptimize::default(),
        enabled: true,
    });
    cfg.accounts.push(acct);
    *st.config.write().await = cfg;
    st.save_config().await?;
    st.log("info", "已从环境变量播种 v2 初始配置（1 账号 + 1 下载器）");
    Ok(())
}
