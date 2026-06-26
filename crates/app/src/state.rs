//! 应用共享状态：配置、已连接的站点/下载器、事件总线。

use std::sync::Arc;

use autopt_downloader::{qbittorrent::QbitClient, transmission::TransmissionClient, Downloader};
use autopt_notify::adapters::{
    BarkNotifier, NtfyNotifier, SmtpNotifier, TelegramNotifier, WebhookNotifier,
};
use autopt_notify::{Notification, Notifier};
use autopt_site::{mteam::MTeamAdapter, SiteAdapter};
use tokio::sync::{broadcast, RwLock};

use crate::config::crypto::Crypto;
use crate::config::{ChannelConfig, Config, ConfigStore};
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
    /// 结构化通知总线（出站通知系统订阅）。
    pub notifications: broadcast::Sender<Notification>,
    pub notifiers: RwLock<Vec<Arc<dyn Notifier>>>,
    /// 最近一次回收预览（dry-run），供 WebUI 展示。
    pub reclaim_preview: RwLock<Vec<crate::orchestrator::ReclaimItem>>,
    /// Telegram 配对会话（内存态，短时）。
    pub pairing: RwLock<std::collections::HashMap<String, crate::telegram::PairSession>>,
    /// Telegram 入站监听句柄。
    pub tg_listener: tokio::sync::Mutex<Option<crate::telegram::TgListenerHandle>>,
    /// 当前临时隧道句柄。
    pub tg_tunnel: tokio::sync::Mutex<Option<crate::telegram::TunnelHandle>>,
    /// 各后台任务的上次 / 下次运行时间（unix 秒，0=未知），供主页展示。
    pub last_scan_at: std::sync::atomic::AtomicI64,
    pub next_scan_at: std::sync::atomic::AtomicI64,
    pub last_reclaim_at: std::sync::atomic::AtomicI64,
    pub next_reclaim_at: std::sync::atomic::AtomicI64,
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
        let (ntx, _nrx) = broadcast::channel(256);
        let st = AppState(Arc::new(Inner {
            store,
            crypto,
            config: RwLock::new(config),
            sites: RwLock::new(vec![]),
            downloaders: RwLock::new(vec![]),
            events: tx,
            notifications: ntx,
            notifiers: RwLock::new(vec![]),
            reclaim_preview: RwLock::new(vec![]),
            pairing: RwLock::new(std::collections::HashMap::new()),
            tg_listener: tokio::sync::Mutex::new(None),
            tg_tunnel: tokio::sync::Mutex::new(None),
            last_scan_at: std::sync::atomic::AtomicI64::new(0),
            next_scan_at: std::sync::atomic::AtomicI64::new(0),
            last_reclaim_at: std::sync::atomic::AtomicI64::new(0),
            next_reclaim_at: std::sync::atomic::AtomicI64::new(0),
        }));
        Ok(st)
    }

    pub fn log(&self, level: &str, msg: impl Into<String>) {
        let _ = self.events.send(Event::now(level, msg));
    }

    /// 发布一个结构化通知到出站通知系统。
    pub fn notify(&self, n: Notification) {
        let _ = self.notifications.send(n);
    }

    /// 仅（重新）构建出站通知渠道（不触碰入站监听，避免自重启循环）。
    pub async fn rebuild_outbound(&self) {
        let cfg = self.config.read().await.clone();
        let mut built: Vec<Arc<dyn Notifier>> = vec![];
        if cfg.notifications.enabled {
            for ch in cfg.notifications.channels.iter().filter(|c| c.enabled) {
                match self.build_notifier(ch, &cfg.network) {
                    Ok(Some(n)) => built.push(n),
                    Ok(None) => {}
                    Err(e) => self.log("warn", format!("通知渠道 {} 构建失败: {e}", ch.id)),
                }
            }
        }
        *self.notifiers.write().await = built;
    }

    fn build_notifier(
        &self,
        ch: &ChannelConfig,
        net: &crate::config::NetworkConfig,
    ) -> anyhow::Result<Option<Arc<dyn Notifier>>> {
        let s = &ch.settings;
        let get = |k: &str| s.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let dec = |k: &str| -> String {
            let enc = get(k);
            if enc.is_empty() {
                String::new()
            } else {
                self.crypto.open(&enc).unwrap_or_default()
            }
        };
        let id = ch.id.clone();
        let n: Arc<dyn Notifier> = match ch.kind.as_str() {
            "telegram" => {
                let token = dec("token_enc");
                let chats: Vec<String> = s
                    .get("chat_ids")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                if token.is_empty() || chats.is_empty() {
                    return Ok(None);
                }
                let api_base = s.get("api_base").and_then(|v| v.as_str());
                Arc::new(TelegramNotifier::new(
                    id,
                    api_base,
                    token,
                    chats,
                    net.proxy_for("telegram"),
                ))
            }
            "webhook" => {
                let url = get("url");
                if url.is_empty() {
                    return Ok(None);
                }
                Arc::new(WebhookNotifier::new(id, url, net.proxy_for("webhook")))
            }
            "bark" => {
                let base = {
                    let b = get("base");
                    if b.is_empty() {
                        "https://api.day.app".to_string()
                    } else {
                        b
                    }
                };
                let key = get("device_key");
                if key.is_empty() {
                    return Ok(None);
                }
                Arc::new(BarkNotifier::new(id, base, key, net.proxy_for("bark")))
            }
            "ntfy" => {
                let server = {
                    let s2 = get("server");
                    if s2.is_empty() {
                        "https://ntfy.sh".to_string()
                    } else {
                        s2
                    }
                };
                let topic = get("topic");
                if topic.is_empty() {
                    return Ok(None);
                }
                let token = dec("token_enc");
                let token = if token.is_empty() { None } else { Some(token) };
                Arc::new(NtfyNotifier::new(
                    id,
                    server,
                    topic,
                    token,
                    net.proxy_for("ntfy"),
                ))
            }
            "smtp" => {
                let host = get("host");
                let port = s.get("port").and_then(|v| v.as_u64()).unwrap_or(587) as u16;
                let username = get("username");
                let password = dec("password_enc");
                let from = get("from");
                let to: Vec<String> = s
                    .get("to")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default();
                let starttls = s.get("starttls").and_then(|v| v.as_bool()).unwrap_or(true);
                if host.is_empty() || from.is_empty() || to.is_empty() {
                    return Ok(None);
                }
                Arc::new(SmtpNotifier::new(
                    id, &host, port, username, password, from, to, starttls,
                )?)
            }
            other => {
                self.log("warn", format!("未知通知渠道类型: {other}"));
                return Ok(None);
            }
        };
        Ok(Some(n))
    }

    /// 重建出站通知渠道 + 同步 Telegram 入站监听。
    pub async fn rebuild_notifiers(&self) {
        self.rebuild_outbound().await;
        crate::telegram::ensure_listener(self).await;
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
                let base = s.base.as_deref().unwrap_or("https://api.m-team.cc");
                let built = MTeamAdapter::with_base(&key, base, cfg.network.proxy_for("site"));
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
                    let proxy = cfg.network.proxy_for("downloader");
                    match QbitClient::connect(&d.name, &d.url, &d.username, &pass, proxy).await {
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
                    let proxy = cfg.network.proxy_for("downloader");
                    match TransmissionClient::connect(&d.name, &d.url, user, Some(&pass), proxy).await
                    {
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
