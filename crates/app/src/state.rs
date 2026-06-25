//! 应用共享状态：配置、已连接的站点/下载器、事件总线。

use std::sync::Arc;

use autopt_downloader::{qbittorrent::QbitClient, transmission::TransmissionClient, Downloader};
use autopt_site::{mteam::MTeamAdapter, SiteAdapter};
use tokio::sync::{broadcast, RwLock};

use crate::config::crypto::Crypto;
use crate::config::{Config, ConfigStore};
use crate::events::Event;

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

pub struct Inner {
    pub store: ConfigStore,
    pub crypto: Crypto,
    pub config: RwLock<Config>,
    pub sites: RwLock<Vec<Arc<dyn SiteAdapter>>>,
    pub downloaders: RwLock<Vec<Arc<dyn Downloader>>>,
    pub events: broadcast::Sender<Event>,
    /// 最近一次回收预览（dry-run），供 WebUI 展示。
    pub reclaim_preview: RwLock<Vec<crate::orchestrator::ReclaimItem>>,
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    pub async fn new(store: ConfigStore, crypto: Crypto) -> anyhow::Result<Self> {
        let config = store.load().await?;
        let (tx, _rx) = broadcast::channel(256);
        let st = AppState(Arc::new(Inner {
            store,
            crypto,
            config: RwLock::new(config),
            sites: RwLock::new(vec![]),
            downloaders: RwLock::new(vec![]),
            events: tx,
            reclaim_preview: RwLock::new(vec![]),
        }));
        Ok(st)
    }

    pub fn log(&self, level: &str, msg: impl Into<String>) {
        let _ = self.events.send(Event::now(level, msg));
    }

    /// 按当前配置（重新）连接站点与下载器。失败的实例跳过并记日志。
    pub async fn rebuild_clients(&self) -> anyhow::Result<()> {
        let cfg = self.config.read().await.clone();

        let mut sites: Vec<Arc<dyn SiteAdapter>> = vec![];
        for s in cfg.sites.iter().filter(|s| s.enabled) {
            if s.kind == "mteam" {
                let key = self.crypto.open(&s.api_key_enc).unwrap_or_default();
                if key.is_empty() {
                    continue;
                }
                let built = match &s.base {
                    Some(b) => MTeamAdapter::with_base(&key, b),
                    None => MTeamAdapter::new(&key),
                };
                match built {
                    Ok(a) => sites.push(Arc::new(a)),
                    Err(e) => self.log("warn", format!("站点 {} 初始化失败: {e}", s.id)),
                }
            }
        }
        *self.sites.write().await = sites;

        let mut dls: Vec<Arc<dyn Downloader>> = vec![];
        for d in cfg.downloaders.iter().filter(|d| d.enabled) {
            let pass = self.crypto.open(&d.password_enc).unwrap_or_default();
            match d.kind.as_str() {
                "qbittorrent" => {
                    match QbitClient::connect(&d.name, &d.url, &d.username, &pass).await {
                        Ok(c) => {
                            self.log("info", format!("已连接 qBittorrent: {}", d.name));
                            dls.push(Arc::new(c));
                        }
                        Err(e) => self.log("error", format!("连接 {} 失败: {e}", d.name)),
                    }
                }
                "transmission" => {
                    let user = if d.username.is_empty() {
                        None
                    } else {
                        Some(d.username.as_str())
                    };
                    match TransmissionClient::connect(&d.name, &d.url, user, Some(&pass)).await {
                        Ok(c) => dls.push(Arc::new(c)),
                        Err(e) => self.log("error", format!("连接 {} 失败: {e}", d.name)),
                    }
                }
                other => self.log("warn", format!("未知下载器类型: {other}")),
            }
        }
        *self.downloaders.write().await = dls;
        Ok(())
    }

    pub async fn save_config(&self) -> anyhow::Result<()> {
        let cfg = self.config.read().await.clone();
        self.store.save(&cfg).await
    }
}
