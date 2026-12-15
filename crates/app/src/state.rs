//! 应用共享状态：配置、已连接的站点/下载器、事件总线。

use std::sync::Arc;

use autopt_downloader::{qbittorrent::QbitClient, Downloader};
use autopt_notify::adapters::{
    BarkNotifier, NtfyNotifier, SmtpNotifier, TelegramNotifier, WebhookNotifier,
};
use autopt_notify::{Notification, Notifier};
use autopt_site::{mteam::MTeamAdapter, SiteAdapter};
use tokio::sync::{broadcast, RwLock};

use crate::config::{AuditEvent, ChannelConfig, Config};
use crate::events::Event;
use crate::obs::ObsStore;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone)]
pub struct AppState(pub Arc<Inner>);

/// 一个账号的运行态：站点适配器 + 其下设下载器客户端。
pub struct AccountRuntime {
    pub id: String,
    pub kind: String,
    pub site: Arc<dyn SiteAdapter>,
    pub downloaders: Vec<DlRuntime>,
}

pub struct DlRuntime {
    pub id: String,
    pub client: Arc<dyn Downloader>,
}

pub struct Inner {
    /// Web 手动扫描和定时扫描不能重复使用同一份账号余额。
    pub scan_locks: tokio::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// 同一下载器的队列写入串行化，避免并发监控都认为另一个任务已释放槽位。
    pub queue_locks: tokio::sync::Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    pub upload_observations: tokio::sync::Mutex<std::collections::HashMap<(String, String, String), autopt_core::holdings::UploadObservation>>,
    /// 数据目录（config.yaml / logs / observations.db 所在）。
    pub data_dir: PathBuf,
    /// 本地观测库（实验性，可运行期开/关）。
    pub obs: RwLock<ObsStore>,
    /// 审计（加/删种）内存计数 + 最近事件环（单次运行有效、不持久化）。
    pub audit: AuditState,
    pub config: RwLock<Config>,
    /// 每个账号的运行态（站点 + 其下载器客户端）。
    pub accounts: RwLock<Vec<AccountRuntime>>,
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
    /// 每账号每任务(`<account>:<job>`)的上次/下次运行时间，供主页展示。
    pub schedule: RwLock<std::collections::HashMap<String, AccountSchedule>>,
    /// 下载器数据分级刷新缓存（运行态、仅内存）。
    pub dl_cache: crate::cache::CacheStore,
    /// 各账号「浮动自适应」最近一轮快照（仅内存）：κ 用于 EMA 抗抖，有效配额/严格度供 WebUI
    /// 实时回显到两个滑条（「自动换挡」可见档位）。键=account_id。
    pub adaptive_state: RwLock<std::collections::HashMap<String, AdaptiveSnapshot>>,
    /// 各账号最近一次站点统计快照（上传/下载/魔力/分享率）。后台低频刷新；仪表盘直接读缓存，
    /// 避免每次请求都实时调站点 profile（慢且触发限频）。键=account_id。
    pub account_profile: RwLock<std::collections::HashMap<String, (autopt_core::model::UserStats, i64)>>,
    /// 各下载器「吞吐饥饿」告警去重（仅内存，边沿触发）：键=`account_id:downloader_id`，
    /// 值=上次告警 unix 秒。持续下不动的盒每小时至多告警一次，避免刷屏；重启后重发一次可接受。
    pub stuck_warn_at: RwLock<std::collections::HashMap<String, i64>>,
    /// 「最近加过/删过」台账（仅内存、可丢弃瞬态）：键=`(account_id, tid)`。
    /// 用途：①删除冷却——被回收/死种/付费止损删掉的种 N 小时内不重新准入（打断「删了下轮又加回」
    /// 死循环，72h 曾白下 305GiB）；②已加台账——tid 解析不出的种（空 comment 老种）每轮都不在
    /// `existing` 集里，靠此台账挡住重复加种（曾单种 72h 重复加 212 次、每次白耗一次站点下载令牌）。
    /// 重启丢失可接受：最坏重加一轮，死种检测/加种失败识别数小时内兜底。
    pub recent_torrents: RwLock<std::collections::HashMap<(String, String), RecentMark>>,
    /// 配置保存防抖代次：每次 PUT 自增，5s 后仅最新一代真正提交（持久化+重建+日志）。
    pub config_gen: std::sync::atomic::AtomicU64,
    /// 最近一次更新检测结果（供 /api/meta 与 WebUI 提示）。
    pub update_status: RwLock<crate::update::UpdateStatus>,
}

/// 一个 (账号, 任务) 的调度时间（unix 秒，0=未知）。
#[derive(Default, Clone, Copy)]
pub struct AccountSchedule {
    pub last: i64,
    pub next: i64,
}

/// 「最近加过/删过」台账条目：时刻 + 类别（类别决定冷却时长，见 orchestrator 的 cooldown 常量）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecentMark {
    pub ts: i64,
    pub kind: RecentKind,
}

/// 台账事件类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecentKind {
    /// 本次运行内已（尝试）加过：挡重复加种（含 qBit 返回 Fails.=已存在的情形）。
    Added,
    /// 被死种检测删除：短冷却（源恢复后允许再试——实证同一种隔天源多了能顺利下完）。
    DeadDeleted,
    /// 被回收（被动以旧换新/主动回收/冷种轮替/清僵尸）删除：长冷却（刚被判低价值，别马上加回）。
    EvictDeleted,
}

impl RecentKind {
    /// 该类别的准入封锁时长（秒）。过期即自动失效（读写时顺手清理，防无界增长）。
    pub fn cooldown_secs(&self) -> i64 {
        match self {
            // 已加台账要长：tid 解析不出的种一直在下载器里，台账一失效就恢复每 15 分钟白耗令牌。
            RecentKind::Added => 48 * 3600,
            RecentKind::DeadDeleted => 6 * 3600,
            RecentKind::EvictDeleted => 24 * 3600,
        }
    }
}

/// 「浮动自适应」最近一轮快照：κ + 当前生效配额/严格度 + 上行利用率（供 WebUI 实时回显档位）。
#[derive(Default, Clone, Copy)]
pub struct AdaptiveSnapshot {
    pub kappa: f64,
    pub upload_share: u8,
    pub strictness: u8,
    pub up_util: Option<f64>,
}


/// 审计：进程内计数（add/delete 累计）+ 最近事件环。单次运行有效，不持久化。
#[derive(Default)]
pub struct AuditState {
    pub added: AtomicU64,
    pub deleted: AtomicU64,
    pub recent: RwLock<VecDeque<AuditEvent>>,
}

impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    pub async fn new(config: Config, obs: ObsStore, data_dir: PathBuf) -> anyhow::Result<Self> {
        let (tx, _rx) = broadcast::channel(256);
        let (ntx, _nrx) = broadcast::channel(256);
        let st = AppState(Arc::new(Inner {
            scan_locks: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            queue_locks: tokio::sync::Mutex::new(std::collections::HashMap::new()),
            upload_observations: tokio::sync::Mutex::new(load_upload_observations(&data_dir)),
            data_dir,
            obs: RwLock::new(obs),
            audit: AuditState::default(),
            config: RwLock::new(config),
            accounts: RwLock::new(vec![]),
            events: tx,
            notifications: ntx,
            notifiers: RwLock::new(vec![]),
            reclaim_preview: RwLock::new(vec![]),
            pairing: RwLock::new(std::collections::HashMap::new()),
            tg_listener: tokio::sync::Mutex::new(None),
            tg_tunnel: tokio::sync::Mutex::new(None),
            schedule: RwLock::new(std::collections::HashMap::new()),
            dl_cache: crate::cache::CacheStore::default(),
            adaptive_state: RwLock::new(std::collections::HashMap::new()),
            account_profile: RwLock::new(std::collections::HashMap::new()),
            stuck_warn_at: RwLock::new(std::collections::HashMap::new()),
            recent_torrents: RwLock::new(std::collections::HashMap::new()),
            config_gen: std::sync::atomic::AtomicU64::new(0),
            update_status: RwLock::new(crate::update::UpdateStatus {
                current: crate::update::current_version().to_string(),
                ..Default::default()
            }),
        }));
        Ok(st)
    }

    pub fn log(&self, level: &str, msg: impl Into<String>) {
        let msg = msg.into();
        // 同时进文件日志(tracing→logroller)与 WebUI 实时流(broadcast)。
        match level {
            "error" => tracing::error!(target: "autopt::app", "{msg}"),
            "warn" => tracing::warn!(target: "autopt::app", "{msg}"),
            "debug" => tracing::debug!(target: "autopt::app", "{msg}"),
            _ => tracing::info!(target: "autopt::app", "{msg}"),
        }
        let _ = self.events.send(Event::now(level, msg));
    }

    /// 记一条审计事件：内存计数 + 最近事件环(cap 200) + 落日志/WebUI 流。
    pub async fn audit(&self, kind: &str, detail: impl Into<String>) {
        let detail = detail.into();
        match kind {
            "add" => {
                self.audit.added.fetch_add(1, Ordering::Relaxed);
            }
            "delete" => {
                self.audit.deleted.fetch_add(1, Ordering::Relaxed);
            }
            _ => {}
        }
        {
            let mut r = self.audit.recent.write().await;
            r.push_front(AuditEvent {
                ts: crate::util::now_secs(),
                kind: kind.to_string(),
                detail: detail.clone(),
            });
            r.truncate(200);
        }
        self.log("info", format!("{kind}: {detail}"));
    }

    /// 本次运行累计「加种」数。
    pub fn audit_added(&self) -> i64 {
        self.audit.added.load(Ordering::Relaxed) as i64
    }
    /// 本次运行累计「删除/回收」数。
    pub fn audit_deleted(&self) -> i64 {
        self.audit.deleted.load(Ordering::Relaxed) as i64
    }
    /// 最近 n 条审计事件（最新在前）。
    pub async fn recent_audit(&self, n: usize) -> Vec<AuditEvent> {
        self.audit.recent.read().await.iter().take(n).cloned().collect()
    }

    /// 记一条「最近加过/删过」台账（空 tid 不记）。顺手清理已过期条目，防 map 无界增长。
    pub async fn mark_recent(&self, account_id: &str, tid: &str, kind: RecentKind) {
        if tid.is_empty() {
            return;
        }
        let now = crate::util::now_secs();
        let mut g = self.recent_torrents.write().await;
        g.retain(|_, m| now - m.ts < m.kind.cooldown_secs());
        g.insert((account_id.to_string(), tid.to_string()), RecentMark { ts: now, kind });
    }

    /// 某账号当前处于准入封锁期（冷却中/已加台账）的 tid 集合快照。
    pub async fn recent_blocked_tids(&self, account_id: &str) -> std::collections::HashSet<String> {
        let now = crate::util::now_secs();
        self.recent_torrents
            .read()
            .await
            .iter()
            .filter(|((acct, _), m)| acct == account_id && now - m.ts < m.kind.cooldown_secs())
            .map(|((_, tid), _)| tid.clone())
            .collect()
    }

    /// 让观测库状态与配置一致（运行期开/关 obs，无需重启）。
    pub async fn sync_obs(&self) -> anyhow::Result<()> {
        let enabled = self.config.read().await.global.observation.enabled;
        let cur = self.obs.read().await.enabled();
        if enabled != cur {
            let ns = ObsStore::open_if_enabled(&self.data_dir, enabled).await?;
            *self.obs.write().await = ns;
        }
        Ok(())
    }

    /// 发布一个结构化通知到出站通知系统。
    pub fn notify(&self, n: Notification) {
        let _ = self.notifications.send(n);
    }

    /// 仅（重新）构建出站通知渠道（不触碰入站监听，避免自重启循环）。
    pub async fn rebuild_outbound(&self) {
        let cfg = self.config.read().await.clone();
        let mut built: Vec<Arc<dyn Notifier>> = vec![];
        if cfg.global.notifications.enabled {
            for ch in cfg.global.notifications.channels.iter().filter(|c| c.enabled) {
                match self.build_notifier(ch, &cfg.global.network) {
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
        let id = ch.id.clone();
        let n: Arc<dyn Notifier> = match ch.kind.as_str() {
            "telegram" => {
                let token = get("token");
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
                let token = get("token");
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
                let password = get("password");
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

    /// 按当前配置（重新）连接每个账号的站点与其下设下载器。失败的实例跳过并记日志。
    pub async fn rebuild_clients(&self) -> anyhow::Result<()> {
        let cfg = self.config.read().await.clone();
        self.upload_observations.lock().await.retain(|(a, d, _), _| cfg.accounts.iter().any(|acct|
            acct.enabled && acct.id == *a && acct.downloaders.iter().any(|dl|
                dl.enabled && dl.id == *d && dl.preference == crate::config::DownloaderPreference::UploadOnly)));
        if let Err(e) = self.save_upload_observations().await {
            self.log("warn", format!("上传生命周期台账保存失败，暂缓生命周期清理: {e}"));
        }
        let site_proxy = cfg.global.network.proxy_for("site");
        let dl_proxy = cfg.global.network.proxy_for("downloader");

        let mut rts: Vec<AccountRuntime> = vec![];
        for acct in cfg.accounts.iter().filter(|a| a.enabled) {
            // 站点适配器
            let site: Arc<dyn SiteAdapter> = match acct.kind.as_str() {
                "mteam" => {
                    let key = acct.api_key.clone();
                    if key.is_empty() {
                        self.log("warn", format!("账号 {} 无 API Key，跳过", acct.id));
                        continue;
                    }
                    let base = cfg
                        .site_type(&acct.kind)
                        .and_then(|s| s.api_base.clone())
                        .unwrap_or_else(|| "https://api.m-team.cc".into());
                    match MTeamAdapter::with_base(&key, &base, site_proxy) {
                        Ok(a) => Arc::new(a),
                        Err(e) => {
                            self.log("warn", format!("账号 {} 站点初始化失败: {e}", acct.id));
                            continue;
                        }
                    }
                }
                other => {
                    self.log("warn", format!("未知站点类型: {other}"));
                    continue;
                }
            };

            // 下设下载器
            let mut dls: Vec<DlRuntime> = vec![];
            for d in acct.downloaders.iter().filter(|d| d.enabled) {
                let pass = d.password.clone();
                let name = format!("{}/{}", acct.id, d.id);
                let client: Option<Arc<dyn Downloader>> = match d.kind.as_str() {
                    "qbittorrent" => {
                        match QbitClient::connect(&name, &d.url, &d.username, &pass, dl_proxy).await {
                            Ok(c) => Some(Arc::new(c)),
                            Err(e) => {
                                self.log("error", format!("连接 {name} 失败: {e}"));
                                None
                            }
                        }
                    }
                    "transmission" => {
                        // Transmission 支持已移除:其 RPC 无 per-file 可用性(文件优化无法做)、无 force-start/
                        // set_share_limits/is_unregistered(队列绕过/魔力保活/自动删移除种全失效),且 set_download_limit
                        // 为 no-op 会让付费种被误标"已停载"却仍全速下载(威胁分享率)。请迁移到 qBittorrent。
                        self.log("error", format!(
                            "下载器 {name}: Transmission 支持已移除(能力缺口过大),该下载器已跳过——请改用 qBittorrent"));
                        None
                    }
                    other => {
                        self.log("warn", format!("未知下载器类型: {other}(该下载器已跳过)"));
                        None
                    }
                };
                if let Some(client) = client {
                    dls.push(DlRuntime {
                        id: d.id.clone(),
                        client,
                    });
                }
            }

            rts.push(AccountRuntime {
                id: acct.id.clone(),
                kind: acct.kind.clone(),
                site,
                downloaders: dls,
            });
        }
        let n_acct = rts.len();
        let n_dl: usize = rts.iter().map(|a| a.downloaders.len()).sum();
        *self.accounts.write().await = rts;
        self.log("info", format!("已连接 {n_acct} 个账号 / {n_dl} 个下载器"));
        Ok(())
    }

    pub async fn save_config(&self) -> anyhow::Result<()> {
        let cfg = self.config.read().await.clone();
        crate::config::save_config(&self.data_dir, &cfg)
    }
}

pub(crate) type UploadLedger = std::collections::HashMap<(String, String, String), autopt_core::holdings::UploadObservation>;
fn load_upload_observations(data_dir: &std::path::Path) -> UploadLedger {
    let path = data_dir.join("upload-lifecycle.json");
    match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<Vec<((String, String, String), autopt_core::holdings::UploadObservation)>>(&bytes) {
            Ok(records) => records.into_iter().collect(),
            Err(_) => { tracing::warn!("上传生命周期台账损坏，重新建立观察基线"); UploadLedger::new() }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => UploadLedger::new(),
        Err(_) => { tracing::warn!("上传生命周期台账不可读，重新建立观察基线"); UploadLedger::new() }
    }
}
impl AppState {
    /// 持锁完成小型原子写入，避免并行下载器监控把较旧台账覆盖新记录。仅存标识/计数/时钟。
    pub async fn save_upload_observations(&self) -> anyhow::Result<()> {
        let records = self.upload_observations.lock().await;
        let bytes = serde_json::to_vec(&records.iter().collect::<Vec<_>>())?;
        save_upload_ledger(&self.data_dir, &bytes)
    }
}
fn save_upload_ledger(data_dir: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    let temporary = data_dir.join("upload-lifecycle.json.tmp");
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(true).write(true);
    #[cfg(unix)] {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(&temporary)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    std::fs::rename(&temporary, data_dir.join("upload-lifecycle.json"))?;
    Ok(())
}
#[cfg(test)]
mod upload_ledger_tests {
    use super::*;
    #[test]
    fn ledger_round_trip_and_corrupt_file_start_new_probation() {
        let dir = std::env::temp_dir().join(format!("autopt-ledger-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let records = vec![(("acct".to_string(), "dl".to_string(), "hash".to_string()), autopt_core::holdings::UploadObservation::default())];
        save_upload_ledger(&dir, &serde_json::to_vec(&records).unwrap()).unwrap();
        assert_eq!(load_upload_observations(&dir).len(), 1);
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join("upload-lifecycle.json")).unwrap().permissions().mode() & 0o777, 0o600);
        }
        save_upload_ledger(&dir, b"invalid").unwrap();
        assert!(load_upload_observations(&dir).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
