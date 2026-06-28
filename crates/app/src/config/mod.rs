//! 配置模型与持久化（v2 以账号为核心，spec 2026-06-27）。
//! 仅持久化配置 + 加密凭据 + 可选审计；无运行态台账。

pub mod crypto;

use anyhow::Context;
use autopt_core::rules::RuleSet;
use autopt_core::scope::ManagementScope;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::path::{Path, PathBuf};
use std::str::FromStr;

// ===================== 顶层 =====================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub global: GlobalConfig,
    #[serde(default = "default_site_types")]
    pub site_types: Vec<SiteTypeConfig>,
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            global: GlobalConfig::default(),
            site_types: default_site_types(),
            accounts: vec![],
        }
    }
}

impl Config {
    /// 取某站点类型的配置。
    pub fn site_type(&self, kind: &str) -> Option<&SiteTypeConfig> {
        self.site_types.iter().find(|s| s.kind == kind)
    }
    pub fn account(&self, id: &str) -> Option<&AccountConfig> {
        self.accounts.iter().find(|a| a.id == id)
    }
}

// ===================== 全局 =====================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GlobalConfig {
    #[serde(default)]
    pub network: NetworkConfig,
    #[serde(default)]
    pub notifications: NotificationConfig,
    #[serde(default)]
    pub tunnel: TunnelConfig,
    #[serde(default)]
    pub refresh: RefreshConfig,
    /// 选种/推荐「预算」调参（运行期可改、无需重编译）。默认值 = 历史硬编码值。
    #[serde(default)]
    pub tuning: autopt_core::tuning::RecommendTuning,
    /// 本地观测（实验性）：是否开启逐种/账号采样写入独立库。默认关。
    #[serde(default)]
    pub observation: ObservationConfig,
    /// 文件日志设置（logroller：本地时区日切 + xz 压缩 + 留存）。
    #[serde(default)]
    pub logging: LoggingConfig,
    /// 自动更新设置。
    #[serde(default)]
    pub update: UpdateConfig,
}

/// 本地观测（实验性功能）。开启后逐小时把在管种/账号快照写入 `data/observations.db`，无限保留，
/// 供日后离线分析/调 `tuning`。**不保证有效**。默认关闭、关时不建库。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ObservationConfig {
    #[serde(default)]
    pub enabled: bool,
}

/// 文件日志设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggingConfig {
    /// 日志等级：error|warn|info|debug|trace。默认 info。
    #[serde(default = "d_log_level")]
    pub level: String,
    /// 保留近多少个（压缩后）轮转日志文件，更旧的删除。默认 30。
    #[serde(default = "d_log_keep")]
    pub keep_files: u64,
    /// 压缩格式：xz|gzip|none。默认 xz。
    #[serde(default = "d_log_compression")]
    pub compression: String,
    /// xz 压缩等级 0–9（仅 compression=xz 时生效）。默认 6。
    #[serde(default = "d_log_xz_level")]
    pub xz_level: u32,
    /// 轮转/时间戳时区：`local`（系统时区，默认）或固定偏移如 `+09:00`/`-05:00`。
    #[serde(default = "d_log_tz")]
    pub timezone: String,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        LoggingConfig {
            level: d_log_level(),
            keep_files: d_log_keep(),
            compression: d_log_compression(),
            xz_level: d_log_xz_level(),
            timezone: d_log_tz(),
        }
    }
}

fn d_log_level() -> String {
    "info".into()
}
fn d_log_keep() -> u64 {
    30
}
fn d_log_compression() -> String {
    "xz".into()
}
fn d_log_xz_level() -> u32 {
    6
}
fn d_log_tz() -> String {
    "local".into()
}

/// 自动更新设置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateConfig {
    /// 是否定期检测新版本（仅检测/提示，不会自动安装）。默认开。
    #[serde(default = "yes")]
    pub auto_check: bool,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        UpdateConfig { auto_check: true }
    }
}

/// 下载器/站点数据分级刷新设置（全局默认；下载器可覆盖——后续阶段）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefreshConfig {
    /// T1 实时（速度+正在下载的种子）刷新秒数。默认 10，范围 1–60。
    #[serde(default = "d_t1")]
    pub t1_secs: u64,
    /// T2 磁盘可用空间刷新秒数。默认 60，范围 10–600。
    #[serde(default = "d_t2")]
    pub t2_secs: u64,
    /// T3 全部种子列表刷新秒数。默认 300，范围 60–3600。
    #[serde(default = "d_t3")]
    pub t3_secs: u64,
    /// 站点数据（魔力用）刷新秒数。默认 600，范围 60–3600。
    #[serde(default = "d_site")]
    pub site_secs: u64,
    /// 上行速度平滑时间窗（秒）。默认 60。
    #[serde(default = "d_ema")]
    pub ema_window_secs: u64,
    /// 上行饱和阈值百分比。默认 90，范围 50–100。
    #[serde(default = "d_satpct")]
    pub upload_saturation_pct: u8,
}

impl Default for RefreshConfig {
    fn default() -> Self {
        RefreshConfig {
            t1_secs: d_t1(),
            t2_secs: d_t2(),
            t3_secs: d_t3(),
            site_secs: d_site(),
            ema_window_secs: d_ema(),
            upload_saturation_pct: d_satpct(),
        }
    }
}

impl RefreshConfig {
    /// 各值夹到允许范围（持久化/使用前调用）。
    pub fn clamped(&self) -> RefreshConfig {
        RefreshConfig {
            t1_secs: self.t1_secs.clamp(1, 60),
            t2_secs: self.t2_secs.clamp(10, 600),
            t3_secs: self.t3_secs.clamp(60, 3600),
            site_secs: self.site_secs.clamp(60, 3600),
            ema_window_secs: self.ema_window_secs.clamp(5, 600),
            upload_saturation_pct: self.upload_saturation_pct.clamp(50, 100),
        }
    }
}

fn d_t1() -> u64 {
    10
}
fn d_t2() -> u64 {
    60
}
fn d_t3() -> u64 {
    300
}
fn d_site() -> u64 {
    600
}
fn d_ema() -> u64 {
    60
}
fn d_satpct() -> u8 {
    90
}

/// cf 隧道：配了命名隧道用命名的，否则回退 trycloudflare（spec §9）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TunnelConfig {
    /// 命名隧道 token（加密）；空=用 trycloudflare 临时隧道。
    #[serde(default)]
    pub named_token_enc: String,
    /// 命名隧道对外域名（如 autopt.example.com）。
    #[serde(default)]
    pub named_hostname: String,
}

// ===================== 站点类型（全局） =====================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteTypeConfig {
    pub kind: String, // "mteam"
    #[serde(default)]
    pub api_base: Option<String>,
    #[serde(default = "default_scan_cron")]
    pub scan_cron: String,
    #[serde(default = "default_reclaim_cron")]
    pub reclaim_cron: String,
    #[serde(default = "default_monitor_cron")]
    pub monitor_cron: String,
    /// 该类站点 HnR 默认（账号可覆盖）。0 = 无 H&R（如 m-team）。
    #[serde(default = "default_hnr_min_seed")]
    pub hnr_min_seed_secs: i64,
    #[serde(default)]
    pub hnr_target_ratio: f64,
    /// 该类站点是否默认走代理（与全局代理范围 site 取或）。
    #[serde(default)]
    pub use_proxy: bool,
    /// 是否默认下载成人区种子（账号可覆盖）。默认关。
    #[serde(default)]
    pub include_adult: bool,
}

fn default_site_types() -> Vec<SiteTypeConfig> {
    vec![SiteTypeConfig {
        kind: "mteam".into(),
        api_base: None,
        scan_cron: default_scan_cron(),
        reclaim_cron: default_reclaim_cron(),
        monitor_cron: default_monitor_cron(),
        // m-team 默认无 H&R 规则：最小做种时长与目标分享率均为 0 ⇒ 种子始终满足 HnR、
        // 不被回收阻塞。需要 H&R 的站点可在站点类型里另设。
        hnr_min_seed_secs: 0,
        hnr_target_ratio: 0.0,
        use_proxy: false,
        include_adult: false,
    }]
}

// ===================== 账号（核心单元） =====================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountConfig {
    pub id: String,
    pub kind: String, // 站点类型
    #[serde(default)]
    pub api_key_enc: String,
    /// cron 覆盖（None=继承站点类型默认）。
    #[serde(default)]
    pub scan_cron: Option<String>,
    #[serde(default)]
    pub reclaim_cron: Option<String>,
    #[serde(default)]
    pub monitor_cron: Option<String>,
    /// 「刷上行」准入规则（仅添加阶段用）。
    #[serde(default)]
    pub upload_rules: RuleSet,
    /// 「刷魔力」准入规则（仅添加阶段用）。
    #[serde(default)]
    pub bonus_rules: RuleSet,
    #[serde(default)]
    pub retention_rules: RuleSet,
    /// HnR 覆盖（None=继承站点类型默认）。
    #[serde(default)]
    pub min_seed_secs: Option<i64>,
    #[serde(default)]
    pub target_ratio: Option<f64>,
    #[serde(default)]
    pub allow_break_hnr: bool,
    /// 加种配额：上行类占比 %（0–100，余下为魔力类）。0=禁用刷上行；100=禁用刷魔力。
    #[serde(default = "default_upload_share")]
    pub upload_share: u8,
    /// 推荐向导筛选严格度 0–100（0=宽松/量多，100=严格/质量高）。仅用于「应用推荐」生成规则。
    #[serde(default = "default_strictness")]
    pub recommend_strictness: u8,
    #[serde(default = "default_max_add")]
    pub max_add_per_cycle: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// 是否下载成人区种子；None=继承站点类型默认。
    #[serde(default)]
    pub include_adult: Option<bool>,
    /// 下设的若干下载器（嵌套，1:1 归属本账号）。
    #[serde(default)]
    pub downloaders: Vec<DownloaderConfig>,
}

impl AccountConfig {
    /// 上行类配额占比 [0,100]。
    pub fn upload_share(&self) -> u8 {
        self.upload_share.min(100)
    }
    /// 把每轮 max_add 拆成 (上行配额, 魔力配额)。某档为 0 即该类禁用。
    pub fn quota_split(&self) -> (u32, u32) {
        let total = self.max_add_per_cycle;
        // u64 防溢出；四舍五入。
        let up = (((total as u64) * (self.upload_share() as u64) + 50) / 100) as u32;
        let up = up.min(total);
        (up, total - up)
    }
    /// 解析有效 cron（账号覆盖优先，否则站点类型默认）。
    pub fn scan_cron<'a>(&'a self, st: &'a SiteTypeConfig) -> &'a str {
        self.scan_cron.as_deref().unwrap_or(&st.scan_cron)
    }
    pub fn reclaim_cron<'a>(&'a self, st: &'a SiteTypeConfig) -> &'a str {
        self.reclaim_cron.as_deref().unwrap_or(&st.reclaim_cron)
    }
    pub fn monitor_cron<'a>(&'a self, st: &'a SiteTypeConfig) -> &'a str {
        self.monitor_cron.as_deref().unwrap_or(&st.monitor_cron)
    }
    /// 是否下载成人区（账号覆盖优先，否则站点类型默认）。
    pub fn include_adult(&self, st: &SiteTypeConfig) -> bool {
        self.include_adult.unwrap_or(st.include_adult)
    }
    pub fn min_seed_secs(&self, st: &SiteTypeConfig) -> i64 {
        self.min_seed_secs.unwrap_or(st.hnr_min_seed_secs)
    }
    pub fn target_ratio(&self, st: &SiteTypeConfig) -> f64 {
        self.target_ratio.unwrap_or(st.hnr_target_ratio)
    }
    pub fn downloader(&self, id: &str) -> Option<&DownloaderConfig> {
        self.downloaders.iter().find(|d| d.id == id)
    }
    /// 本账号专属标签。
    pub fn tag(&self) -> String {
        format!("autopt:acct:{}", self.id)
    }
}

// ===================== 下载器（账号下设） =====================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloaderConfig {
    pub id: String,
    pub kind: String, // qbittorrent | transmission
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password_enc: String,
    /// 此下载器容量上限（字节）；None=不限。
    #[serde(default)]
    pub capacity_cap: Option<u64>,
    #[serde(default)]
    pub save_path: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub management_scope: ManagementScope,
    /// 账号内多下载器加权分配的目标填充率。
    #[serde(default = "default_weight")]
    pub weight: f64,
    /// 额外缓存容量（字节）。常规加种始终以 `capacity_cap` 为目标上限；
    /// 仅当常规空间已满、且现有旧种都未达 H&R 无法回收时，允许临时超出 `capacity_cap`、
    /// 借用这部分空间先收下一个高价值突发新种，随后的回收会继续清理低价值旧种，
    /// 把托管总量压回 `capacity_cap` 以内。0=不允许超额。
    #[serde(default)]
    pub extra_buffer_bytes: u64,
    /// 回收策略（始终启用其一）：
    /// - `Passive`（仅被动）：只在加种空间不足时以旧换新；
    /// - `Active`（主动，含被动）：定时维持预留 + 加种时以旧换新。
    #[serde(default)]
    pub reclaim_strategy: ReclaimStrategy,
    #[serde(default = "yes")]
    pub paused_on_add: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
}

/// 回收策略（二选一，回收始终开启）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReclaimStrategy {
    /// 仅被动：只在加种时空间不足才以旧换新。默认。
    #[default]
    Passive,
    /// 主动（含被动）：定时维持预留空间 + 加种时以旧换新。
    Active,
}

impl DownloaderConfig {
    /// 是否执行主动（定时）回收。
    pub fn does_active_reclaim(&self) -> bool {
        self.reclaim_strategy == ReclaimStrategy::Active
    }
    /// 是否执行被动（加种时以旧换新）回收——两种策略都含被动。
    pub fn does_passive_reclaim(&self) -> bool {
        true
    }
}

// ===================== 网络/代理 =====================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct NetworkConfig {
    #[serde(default)]
    pub proxy_url: Option<String>,
    #[serde(default)]
    pub scopes: ProxyScopes,
}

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
    #[serde(default)]
    pub smtp: bool,
    /// 更新检测 + 自更新下载 + asset-mirror 资源（含 cloudflared）是否走代理。
    #[serde(default)]
    pub update: bool,
}

impl NetworkConfig {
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
            "update" => self.scopes.update,
            _ => false,
        };
        on.then_some(url)
    }
}

// ===================== 通知 =====================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationConfig {
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub channels: Vec<ChannelConfig>,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelConfig {
    pub id: String,
    pub kind: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default)]
    pub settings: serde_json::Value,
}

pub fn secret_fields(kind: &str) -> &'static [&'static str] {
    match kind {
        "telegram" => &["token"],
        "ntfy" => &["token"],
        "smtp" => &["password"],
        _ => &[],
    }
}

// ===================== 默认值 =====================

fn yes() -> bool {
    true
}
fn default_weight() -> f64 {
    1.0
}
/// HnR 最小做种时长默认：0 = 无 H&R（m-team 默认）。
fn default_hnr_min_seed() -> i64 {
    0
}
fn default_max_add() -> u32 {
    5
}
fn default_upload_share() -> u8 {
    50
}
fn default_strictness() -> u8 {
    50
}
fn default_summary_interval() -> u64 {
    21_600
}
fn default_scan_cron() -> String {
    "0 */15 * * * *".into() // 每 15 分钟
}
fn default_reclaim_cron() -> String {
    "0 */5 * * * *".into() // 每 5 分钟
}
fn default_monitor_cron() -> String {
    "0 * * * * *".into() // 每分钟
}

// ===================== 审计 + 存储 =====================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEvent {
    pub ts: i64,
    pub kind: String,
    pub detail: String,
}


// ===== 配置文件持久化（config.yaml）=====

/// 配置文件路径：`<data_dir>/config.yaml`。
pub fn config_path(data_dir: &Path) -> PathBuf {
    data_dir.join("config.yaml")
}

/// 从 `config.yaml` 读取配置；文件不存在则返回默认配置。
pub fn load_config(data_dir: &Path) -> anyhow::Result<Config> {
    let path = config_path(data_dir);
    if !path.exists() {
        return Ok(Config::default());
    }
    let text =
        std::fs::read_to_string(&path).with_context(|| format!("读取 {}", path.display()))?;
    serde_yml::from_str(&text).context("解析 config.yaml")
}

/// 保存配置到 `config.yaml`：先把旧文件备份为 `config.yaml.bak`（只留一份），再原子写（temp+rename）。
pub fn save_config(data_dir: &Path, cfg: &Config) -> anyhow::Result<()> {
    let path = config_path(data_dir);
    let yaml = serde_yml::to_string(cfg).context("序列化配置为 YAML")?;
    if path.exists() {
        let bak = path.with_extension("yaml.bak");
        let _ = std::fs::copy(&path, &bak);
    }
    let tmp = path.with_extension("yaml.tmp");
    std::fs::write(&tmp, yaml.as_bytes()).with_context(|| format!("写入 {}", tmp.display()))?;
    std::fs::rename(&tmp, &path).with_context(|| format!("重命名到 {}", path.display()))?;
    Ok(())
}

/// 一次性迁移：若存在旧 `autopt.db` 且尚无 `config.yaml`，把 db 里的 config 读出写成 yaml。
/// 仅迁移配置；旧 db 中的历史观测数据保持原样（可手动删除）。返回是否发生了迁移。
pub async fn migrate_db_to_yaml(data_dir: &Path) -> anyhow::Result<bool> {
    let yaml = config_path(data_dir);
    let db = data_dir.join("autopt.db");
    if yaml.exists() || !db.exists() {
        return Ok(false);
    }
    let url = format!("sqlite://{}", db.display());
    let opts = SqliteConnectOptions::from_str(&url)?.create_if_missing(false);
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await?;
    let row: Option<(String,)> = sqlx::query_as("SELECT value FROM kv WHERE key='config'")
        .fetch_optional(&pool)
        .await
        .ok()
        .flatten();
    pool.close().await;
    let Some((v,)) = row else {
        return Ok(false);
    };
    let cfg: Config = serde_json::from_str(&v).context("解析旧 db 配置")?;
    save_config(data_dir, &cfg)?;
    Ok(true)
}

// ===================== 校验（安全引擎，spec §6） =====================

/// 同站(同 SiteType)多个账号的下载器若指向相同 host，疑似同 IP 多账号——返回告警列表。
pub fn same_ip_warnings(cfg: &Config) -> Vec<String> {
    use std::collections::HashMap;
    // (kind, host) -> [account_id]
    let mut map: HashMap<(String, String), Vec<String>> = HashMap::new();
    for acct in &cfg.accounts {
        for d in &acct.downloaders {
            if let Some(host) = host_of(&d.url) {
                map.entry((acct.kind.clone(), host))
                    .or_default()
                    .push(acct.id.clone());
            }
        }
    }
    let mut warns = vec![];
    for ((kind, host), accts) in map {
        let mut uniq: Vec<String> = accts;
        uniq.sort();
        uniq.dedup();
        if uniq.len() > 1 {
            warns.push(format!(
                "⚠ 同站点({kind})的多个账号 [{}] 的下载器指向相同主机 {host}，疑似同一 IP 多账号——封号高危！",
                uniq.join(", ")
            ));
        }
    }
    warns
}

fn host_of(url: &str) -> Option<String> {
    let s = url.split("://").nth(1).unwrap_or(url);
    let host = s.split('/').next()?.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_yaml_roundtrip_and_backup() {
        let dir = std::env::temp_dir().join(format!("autopt_cfg_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        // 文件不存在 → 默认配置。
        let c = load_config(&dir).unwrap();
        assert!(c.accounts.is_empty());
        assert!(c.site_type("mteam").is_some());

        let mut cfg = Config::default();
        cfg.accounts.push(AccountConfig {
            id: "a1".into(),
            kind: "mteam".into(),
            api_key_enc: "deadbeef".into(),
            scan_cron: None,
            reclaim_cron: None,
            monitor_cron: None,
            upload_rules: RuleSet::default(),
            bonus_rules: RuleSet::default(),
            retention_rules: RuleSet::default(),
            min_seed_secs: None,
            target_ratio: None,
            allow_break_hnr: false,
            upload_share: 50,
            recommend_strictness: 50,
            max_add_per_cycle: 5,
            enabled: true,
            include_adult: None,
            downloaders: vec![],
        });
        save_config(&dir, &cfg).unwrap();
        let back = load_config(&dir).unwrap();
        assert_eq!(back.accounts.len(), 1);
        assert_eq!(back.accounts[0].tag(), "autopt:acct:a1");
        // 再存一次 → 应生成 .bak。
        save_config(&dir, &cfg).unwrap();
        assert!(config_path(&dir).with_extension("yaml.bak").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_yaml_fills_defaults() {
        // 旧/精简 yaml 缺新字段 → serde 默认补齐（向后兼容）。
        let y = "accounts: []\n";
        let c: Config = serde_yml::from_str(y).unwrap();
        assert!(!c.global.observation.enabled);
        assert_eq!(c.global.logging.level, "info");
        assert_eq!(c.global.logging.keep_files, 30);
        assert!(c.global.update.auto_check);
    }

    #[test]
    fn cron_inheritance() {
        let st = &default_site_types()[0];
        let acct = AccountConfig {
            id: "a".into(),
            kind: "mteam".into(),
            api_key_enc: String::new(),
            scan_cron: Some("0 0 * * * *".into()),
            reclaim_cron: None,
            monitor_cron: None,
            upload_rules: RuleSet::default(),
            bonus_rules: RuleSet::default(),
            retention_rules: RuleSet::default(),
            min_seed_secs: None,
            target_ratio: None,
            allow_break_hnr: false,
            upload_share: 50,
            recommend_strictness: 50,
            max_add_per_cycle: 5,
            enabled: true,
            include_adult: None,
            downloaders: vec![],
        };
        assert_eq!(acct.scan_cron(st), "0 0 * * * *"); // 覆盖
        assert_eq!(acct.reclaim_cron(st), st.reclaim_cron); // 继承
    }

    #[test]
    fn same_ip_detection() {
        let mut cfg = Config::default();
        let mk = |id: &str, url: &str| AccountConfig {
            id: id.into(),
            kind: "mteam".into(),
            api_key_enc: String::new(),
            scan_cron: None,
            reclaim_cron: None,
            monitor_cron: None,
            upload_rules: RuleSet::default(),
            bonus_rules: RuleSet::default(),
            retention_rules: RuleSet::default(),
            min_seed_secs: None,
            target_ratio: None,
            allow_break_hnr: false,
            upload_share: 50,
            recommend_strictness: 50,
            max_add_per_cycle: 5,
            enabled: true,
            include_adult: None,
            downloaders: vec![DownloaderConfig {
                id: "d".into(),
                kind: "qbittorrent".into(),
                url: url.into(),
                username: String::new(),
                password_enc: String::new(),
                capacity_cap: None,
                save_path: None,
                category: None,
                management_scope: ManagementScope::default(),
                weight: 1.0,
                extra_buffer_bytes: 0,
                reclaim_strategy: ReclaimStrategy::Passive,
                paused_on_add: true,
                enabled: true,
            }],
        };
        // 两个 mteam 账号指向同一 host -> 告警
        cfg.accounts.push(mk("a1", "https://box.example.com:8080/"));
        cfg.accounts.push(mk("a2", "https://box.example.com:9090/"));
        let w = same_ip_warnings(&cfg);
        assert_eq!(w.len(), 1, "{w:?}");
        // 不同 host -> 无告警
        cfg.accounts[1].downloaders[0].url = "https://other.example.com/".into();
        assert!(same_ip_warnings(&cfg).is_empty());
    }
}
