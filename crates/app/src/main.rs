//! autopt 应用入口：装配配置/状态/编排/HTTP，并提供 WebUI 静态资源。

mod config;
mod embed;
mod events;
mod http;
mod notify_manager;
mod orchestrator;
mod schema;
mod state;
mod telegram;
mod util;

use std::sync::Arc;

use config::crypto::Crypto;
use config::{Config, ConfigStore, DownloaderConfig, ReclaimMode, SiteConfig};
use orchestrator::Orchestrator;
use state::AppState;
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};

/// serde 默认值助手。
pub fn config_true() -> bool {
    true
}

const ONE_TIB: u64 = 1_099_511_627_776;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    let data_dir = std::env::var("AUTOPT_DATA_DIR").unwrap_or_else(|_| "data".into());
    std::fs::create_dir_all(&data_dir).ok();
    let crypto = Crypto::resolve(std::path::Path::new(&data_dir).join("master.key").as_path())?;
    let store = ConfigStore::open(&format!("sqlite://{data_dir}/autopt.db")).await?;
    let state = AppState::new(store, crypto).await?;

    bootstrap_from_env(&state).await?;
    if let Err(e) = state.rebuild_clients().await {
        tracing::warn!("初始化客户端失败: {e}");
    }
    state.rebuild_notifiers().await;

    let orch = Arc::new(Orchestrator::new(state.clone()));
    orch.clone().spawn();
    notify_manager::spawn(state.clone());
    notify_manager::spawn_summary(state.clone());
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
    let app = app.layer(CorsLayer::permissive());

    let addr = std::env::var("AUTOPT_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("autopt listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

/// 首次运行时，从环境变量播种配置（便于联调；凭据立即加密落库，不写明文）。
async fn bootstrap_from_env(st: &AppState) -> anyhow::Result<()> {
    let mut cfg: Config = st.config.read().await.clone();
    let mut changed = false;

    if cfg.sites.is_empty() {
        if let Ok(key) = std::env::var("MTEAM_API_KEY") {
            if !key.trim().is_empty() {
                cfg.sites.push(SiteConfig {
                    id: "mteam".into(),
                    kind: "mteam".into(),
                    api_key_enc: st.crypto.seal(key.trim())?,
                    base: None,
                    enabled: true,
                });
                changed = true;
            }
        }
    }
    if cfg.downloaders.is_empty() {
        if let (Ok(url), Ok(user), Ok(pass)) = (
            std::env::var("QBIT_URL"),
            std::env::var("QBIT_USER"),
            std::env::var("QBIT_PASS"),
        ) {
            cfg.downloaders.push(DownloaderConfig {
                id: "qbit".into(),
                kind: "qbittorrent".into(),
                name: "qbit".into(),
                url,
                username: user,
                password_enc: st.crypto.seal(&pass)?,
                enabled: true,
            });
            changed = true;
        }
    }
    if changed {
        cfg.prefs.capacity_cap = Some(
            std::env::var("AUTOPT_CAP_BYTES")
                .ok()
                .and_then(|s| s.parse().ok())
                .unwrap_or(ONE_TIB),
        );
        cfg.prefs.adopt_existing_on_first_attach = true; // 测试实例：接管全部现有种子
        cfg.prefs.reclaim_mode = ReclaimMode::DryRun; // 安全：本会话只算不删
        *st.config.write().await = cfg;
        st.save_config().await?;
        st.log("info", "已从环境变量播种初始配置");
    }
    Ok(())
}
