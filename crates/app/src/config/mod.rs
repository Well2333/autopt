//! 配置模型与持久化（spec §2.1：仅配置 + 加密凭据落盘，无运行态台账）。

pub mod crypto;

use anyhow::Context;
use autopt_core::rules::RuleSet;
use autopt_core::scope::ManagementScope;
use autopt_core::scoring::{EvictionGranularity, Objective, ScoringWeights};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
use std::str::FromStr;

/// 站点配置。`api_key_enc` 为密文（hex）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteConfig {
    pub id: String,
    pub kind: String, // "mteam"
    #[serde(default)]
    pub api_key_enc: String,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

/// 下载器配置。`password_enc` 为密文（hex）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderConfig {
    pub id: String,
    pub kind: String, // "qbittorrent" | "transmission"
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password_enc: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

/// 回收时机（spec §19.1）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReclaimTiming {
    #[default]
    OnPressure,
    EagerBuffer,
    ReplaceOnBetter,
}

/// 回收模式：本会话强制 dry-run（spec 安全约束）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReclaimMode {
    #[default]
    DryRun,
    Live,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Prefs {
    #[serde(default)]
    pub objective: Objective,
    /// 权重覆盖；None 用 objective 默认。
    #[serde(default)]
    pub weights_override: Option<ScoringWeights>,
    #[serde(default)]
    pub eviction: EvictionGranularity,
    #[serde(default)]
    pub reclaim_timing: ReclaimTiming,
    #[serde(default)]
    pub reclaim_mode: ReclaimMode,
    #[serde(default)]
    pub management_scope: ManagementScope,
    /// 首次自动接管：新下载器若无任何 autopt 标签则整体纳管（默认关）。
    #[serde(default)]
    pub adopt_existing_on_first_attach: bool,
    #[serde(default = "default_reserve")]
    pub reserve_bytes: u64,
    /// eager_buffer 模式下额外保留的空闲。
    #[serde(default)]
    pub buffer_bytes: u64,
    /// autopt 可用空间上限（如 1TB）。
    #[serde(default)]
    pub capacity_cap: Option<u64>,
    #[serde(default = "default_min_seed")]
    pub min_seed_secs: i64,
    #[serde(default)]
    pub target_ratio: f64,
    #[serde(default)]
    pub allow_break_hnr: bool,
    #[serde(default)]
    pub save_path: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default = "yes")]
    pub paused_on_add: bool,
    /// 是否自动加种。autopt 的核心功能，**默认开启**；关闭则只在日志/通知列出候选、不实际加种。
    #[serde(default = "yes")]
    pub auto_download: bool,
    /// 每轮最多加种数。
    #[serde(default = "default_max_add")]
    pub max_add_per_cycle: u32,
    #[serde(default = "default_scan_interval")]
    pub scan_interval_secs: u64,
    #[serde(default = "default_monitor_interval")]
    pub monitor_interval_secs: u64,
    #[serde(default = "default_reclaim_interval")]
    pub reclaim_interval_secs: u64,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            objective: Objective::default(),
            weights_override: None,
            eviction: EvictionGranularity::default(),
            reclaim_timing: ReclaimTiming::default(),
            reclaim_mode: ReclaimMode::default(),
            management_scope: ManagementScope::default(),
            adopt_existing_on_first_attach: false,
            reserve_bytes: default_reserve(),
            buffer_bytes: 0,
            capacity_cap: None,
            min_seed_secs: default_min_seed(),
            target_ratio: 0.0,
            allow_break_hnr: false,
            save_path: None,
            category: None,
            paused_on_add: true,
            auto_download: true,
            max_add_per_cycle: default_max_add(),
            scan_interval_secs: default_scan_interval(),
            monitor_interval_secs: default_monitor_interval(),
            reclaim_interval_secs: default_reclaim_interval(),
        }
    }
}

impl Prefs {
    pub fn weights(&self) -> ScoringWeights {
        self.weights_override.unwrap_or_else(|| self.objective.weights())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub sites: Vec<SiteConfig>,
    #[serde(default)]
    pub downloaders: Vec<DownloaderConfig>,
    #[serde(default)]
    pub admission_rules: RuleSet,
    #[serde(default)]
    pub retention_rules: RuleSet,
    #[serde(default)]
    pub prefs: Prefs,
    #[serde(default)]
    pub notifications: NotificationConfig,
    #[serde(default)]
    pub network: NetworkConfig,
}

/// 网络/代理配置：用户可选哪些请求走代理（spec §23）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NetworkConfig {
    /// 代理地址，如 `http://127.0.0.1:7890` 或 `socks5://127.0.0.1:1080`。
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub scopes: ProxyScopes,
}

/// 代理生效范围（默认全关）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProxyScopes {
    #[serde(default)]
    pub telegram: bool,
    #[serde(default)]
    pub site: bool,
    #[serde(default)]
    pub downloader: bool,
    #[serde(default)]
    pub webhook: bool,
    #[serde(default)]
    pub bark: bool,
    #[serde(default)]
    pub ntfy: bool,
    /// 注：SMTP 经代理当前不生效（lettre 限制）。
    #[serde(default)]
    pub smtp: bool,
}

impl NetworkConfig {
    /// 若该范围启用且配置了代理，返回代理地址。
    pub fn proxy_for(&self, scope: &str) -> Option<&str> {
        let url = self.proxy_url.as_deref().filter(|s| !s.is_empty())?;
        let on = match scope {
            "telegram" => self.scopes.telegram,
            "site" => self.scopes.site,
            "downloader" => self.scopes.downloader,
            "webhook" => self.scopes.webhook,
            "bark" => self.scopes.bark,
            "ntfy" => self.scopes.ntfy,
            "smtp" => self.scopes.smtp,
            _ => false,
        };
        if on {
            Some(url)
        } else {
            None
        }
    }
}

/// 通知配置（spec §22）。各渠道的 secret 字段以 `*_enc` 加密存储。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationConfig {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub channels: Vec<ChannelConfig>,
    /// 每事件类型(kind id)的路由/模板设置；缺省用默认（启用、全渠道）。
    #[serde(default)]
    pub events: std::collections::BTreeMap<String, autopt_notify::RoutingSetting>,
    #[serde(default = "default_summary_interval")]
    pub summary_interval_secs: u64,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        NotificationConfig {
            enabled: true,
            channels: vec![],
            events: Default::default(),
            summary_interval_secs: default_summary_interval(),
        }
    }
}

/// 一个通知渠道。`settings` 为该渠道类型的参数（secret 字段以 `*_enc` 存）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelConfig {
    pub id: String,
    pub kind: String, // telegram | webhook | bark | ntfy | smtp
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub settings: serde_json::Value,
}

fn default_summary_interval() -> u64 {
    21_600 // 6h
}

/// 各渠道类型的明文 secret 字段名（PUT 时加密为 `<name>_enc`）。
pub fn secret_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "telegram" => &["token"],
        "ntfy" => &["token"],
        "smtp" => &["password"],
        _ => &[],
    }
}

fn yes() -> bool {
    true
}
fn default_reserve() -> u64 {
    10 * 1_073_741_824
}
fn default_min_seed() -> i64 {
    3 * 86_400
}
fn default_scan_interval() -> u64 {
    900
}
fn default_monitor_interval() -> u64 {
    60
}
fn default_reclaim_interval() -> u64 {
    300
}
fn default_max_add() -> u32 {
    5
}

/// 审计事件（可选历史，spec §14）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub ts: i64,
    pub kind: String,
    pub detail: String,
}

/// 配置存储：SQLite。仅存配置 + 加密凭据 + 可选审计日志。
#[derive(Clone)]
pub struct ConfigStore {
    pool: SqlitePool,
}

impl ConfigStore {
    pub async fn open(db_path: &str) -> anyhow::Result<Self> {
        let opts = SqliteConnectOptions::from_str(db_path)
            .context("解析数据库路径")?
            .create_if_missing(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(opts)
            .await
            .context("连接 SQLite")?;
        sqlx::query("CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            .execute(&pool)
            .await?;
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS audit_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL, kind TEXT NOT NULL, detail TEXT NOT NULL)",
        )
        .execute(&pool)
        .await?;
        Ok(ConfigStore { pool })
    }

    pub async fn load(&self) -> anyhow::Result<Config> {
        let row: Option<(String,)> = sqlx::query_as("SELECT value FROM kv WHERE key='config'")
            .fetch_optional(&self.pool)
            .await?;
        match row {
            Some((v,)) => Ok(serde_json::from_str(&v).context("解析配置 JSON")?),
            None => Ok(Config::default()),
        }
    }

    pub async fn save(&self, cfg: &Config) -> anyhow::Result<()> {
        let json = serde_json::to_string(cfg)?;
        sqlx::query(
            "INSERT INTO kv(key,value) VALUES('config',?1)
             ON CONFLICT(key) DO UPDATE SET value=?1",
        )
        .bind(json)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn append_audit(&self, ts: i64, kind: &str, detail: &str) -> anyhow::Result<()> {
        sqlx::query("INSERT INTO audit_log(ts,kind,detail) VALUES(?,?,?)")
            .bind(ts)
            .bind(kind)
            .bind(detail)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn recent_audit(&self, limit: i64) -> anyhow::Result<Vec<AuditEvent>> {
        let rows: Vec<(i64, String, String)> =
            sqlx::query_as("SELECT ts,kind,detail FROM audit_log ORDER BY id DESC LIMIT ?")
                .bind(limit)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows
            .into_iter()
            .map(|(ts, kind, detail)| AuditEvent { ts, kind, detail })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn store_roundtrip_and_audit() {
        let store = ConfigStore::open("sqlite::memory:").await.unwrap();
        // 空库返回默认
        let c = store.load().await.unwrap();
        assert!(c.sites.is_empty());
        // 保存后能读回
        let mut cfg = Config::default();
        cfg.sites.push(SiteConfig {
            id: "mteam".into(),
            kind: "mteam".into(),
            api_key_enc: "deadbeef".into(),
            base: None,
            enabled: true,
        });
        cfg.prefs.capacity_cap = Some(1_099_511_627_776);
        store.save(&cfg).await.unwrap();
        let back = store.load().await.unwrap();
        assert_eq!(back.sites.len(), 1);
        assert_eq!(back.prefs.capacity_cap, Some(1_099_511_627_776));
        // 审计
        store.append_audit(123, "add", "x").await.unwrap();
        let log = store.recent_audit(10).await.unwrap();
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].kind, "add");
    }

    #[test]
    fn prefs_defaults_safe() {
        let p = Prefs::default();
        assert_eq!(p.reclaim_mode, ReclaimMode::DryRun);
        assert_eq!(p.reclaim_timing, ReclaimTiming::OnPressure);
        assert!(!p.adopt_existing_on_first_attach);
        assert_eq!(p.management_scope, ManagementScope::ByTag);
    }
}
