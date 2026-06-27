//! 配置模型与持久化（v2 以账号为核心，spec 2026-06-27）。
//! 仅持久化配置 + 加密凭据 + 可选审计；无运行态台账。

pub mod crypto;

use anyhow::Context;
use autopt_core::rules::RuleSet;
use autopt_core::scope::ManagementScope;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use sqlx::SqlitePool;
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
    #[serde(default)]
    pub telemetry: TelemetryConfig,
}

/// 匿名遥测（opt-in，默认关）。开启后才会把**匿名化、非隐私**特征上报到 PostHog Cloud，
/// 并可从云端拉取「调教后的参数组合」；关闭则只在本地积累、用当前固定权重。双区(EU/US)择优。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryConfig {
    /// 总开关，默认关。未开启绝不外发任何数据。
    #[serde(default)]
    pub enabled: bool,
    /// 用户是否已就「是否参与」做过选择（用于是否再弹窗征询）。
    #[serde(default)]
    pub decided: bool,
    /// 区域偏好："auto"=按可达性/延迟择优，或固定 "eu"/"us"。
    #[serde(default = "default_region")]
    pub region: String,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        TelemetryConfig { enabled: false, decided: false, region: default_region() }
    }
}

fn default_region() -> String {
    "auto".into()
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
    #[serde(default)]
    pub telemetry: bool,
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
            "telemetry" => self.scopes.telemetry,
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

/// 一条逐种观测样本（遥测上报读取用）。
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ObsTorrentRow {
    pub ts: i64,
    pub account: String,
    pub tid: String,
    pub size_bytes: i64,
    pub seeders: i64,
    pub leechers: i64,
    pub discount: String,
    pub free_remaining: i64,
    pub official: bool,
    pub uploaded: i64,
    pub seeding_secs: i64,
    pub upspeed: i64,
}

/// 生成 128bit 随机十六进制 id（用系统熵，不引入额外依赖；仅作匿名分组用，非安全用途）。
fn random_hex_id() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut s = String::with_capacity(32);
    for _ in 0..2 {
        let h = std::collections::hash_map::RandomState::new().build_hasher().finish();
        s.push_str(&format!("{h:016x}"));
    }
    s
}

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
        // 长期观测样本（本地积累，供日后数据分析/云端调参）：逐个托管种的群体(做种/下载人数)
        // 与实测产出快照。无隐私字段（不含站点用户名/IP/凭据/种子名）。
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS obs_torrent (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL, account TEXT NOT NULL, tid TEXT NOT NULL,
                size_bytes INTEGER NOT NULL, seeders INTEGER NOT NULL, leechers INTEGER NOT NULL,
                discount TEXT NOT NULL, free_remaining INTEGER NOT NULL, official INTEGER NOT NULL,
                uploaded INTEGER NOT NULL, seeding_secs INTEGER NOT NULL, upspeed INTEGER NOT NULL)",
        )
        .execute(&pool)
        .await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_obs_torrent_ts ON obs_torrent(ts)")
            .execute(&pool)
            .await?;
        // 账号级快照：用于反推「魔力」相关变量（魔力是账号级、官方不按种归属，只能靠增量分析）。
        sqlx::query(
            "CREATE TABLE IF NOT EXISTS obs_account (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                ts INTEGER NOT NULL, account TEXT NOT NULL,
                uploaded INTEGER NOT NULL, downloaded INTEGER NOT NULL,
                bonus REAL NOT NULL, managed INTEGER NOT NULL)",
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

    /// 累计某类审计事件的条数（如 "add" / "delete"），查询失败按 0 计。
    pub async fn count_kind(&self, kind: &str) -> i64 {
        sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM audit_log WHERE kind=?")
            .bind(kind)
            .fetch_one(&self.pool)
            .await
            .map(|(n,)| n)
            .unwrap_or(0)
    }

    /// 写入一条逐种观测样本（长期数据积累）。
    #[allow(clippy::too_many_arguments)]
    pub async fn insert_obs_torrent(
        &self, ts: i64, account: &str, tid: &str, size_bytes: u64, seeders: u64, leechers: u64,
        discount: &str, free_remaining: i64, official: bool, uploaded: u64, seeding_secs: i64,
        upspeed: u64,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO obs_torrent(ts,account,tid,size_bytes,seeders,leechers,discount,\
             free_remaining,official,uploaded,seeding_secs,upspeed) \
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
        )
        .bind(ts).bind(account).bind(tid).bind(size_bytes as i64).bind(seeders as i64)
        .bind(leechers as i64).bind(discount).bind(free_remaining).bind(official as i64)
        .bind(uploaded as i64).bind(seeding_secs).bind(upspeed as i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 写入一条账号级观测样本（魔力/分享率增量分析用）。
    pub async fn insert_obs_account(
        &self, ts: i64, account: &str, uploaded: u64, downloaded: u64, bonus: f64, managed: i64,
    ) -> anyhow::Result<()> {
        sqlx::query(
            "INSERT INTO obs_account(ts,account,uploaded,downloaded,bonus,managed) VALUES(?,?,?,?,?,?)",
        )
        .bind(ts).bind(account).bind(uploaded as i64).bind(downloaded as i64).bind(bonus).bind(managed)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// 通用 kv 读（运行态小状态，如遥测水位/上次成功上报时间）。
    pub async fn get_kv(&self, key: &str) -> Option<String> {
        sqlx::query_as::<_, (String,)>("SELECT value FROM kv WHERE key=?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten()
            .map(|(v,)| v)
    }

    /// 通用 kv 写。
    pub async fn set_kv(&self, key: &str, value: &str) {
        let _ = sqlx::query("INSERT INTO kv(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=?2")
            .bind(key)
            .bind(value)
            .execute(&self.pool)
            .await;
    }

    /// 取 `ts` 之后的逐种观测样本（遥测上报用，limit 防一次过多）。
    pub async fn obs_torrent_since(&self, ts: i64, limit: i64) -> Vec<ObsTorrentRow> {
        sqlx::query_as::<_, ObsTorrentRow>(
            "SELECT ts,account,tid,size_bytes,seeders,leechers,discount,free_remaining,official,\
             uploaded,seeding_secs,upspeed FROM obs_torrent WHERE ts > ? ORDER BY ts ASC LIMIT ?",
        )
        .bind(ts)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .unwrap_or_default()
    }

    /// 取（不存在则生成并持久化）匿名安装 id——仅用于把同一安装的遥测事件归组，绝不含身份信息。
    pub async fn get_or_create_anon_id(&self) -> String {
        if let Ok(Some((v,))) =
            sqlx::query_as::<_, (String,)>("SELECT value FROM kv WHERE key='telemetry_anon_id'")
                .fetch_optional(&self.pool)
                .await
        {
            if !v.is_empty() {
                return v;
            }
        }
        let id = random_hex_id();
        let _ = sqlx::query(
            "INSERT INTO kv(key,value) VALUES('telemetry_anon_id',?1) ON CONFLICT(key) DO NOTHING",
        )
        .bind(&id)
        .execute(&self.pool)
        .await;
        id
    }

    /// 观测样本累计条数（torrent + account），用于 UI/诊断展示。
    pub async fn count_obs(&self) -> i64 {
        let t = sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM obs_torrent")
            .fetch_one(&self.pool).await.map(|(n,)| n).unwrap_or(0);
        let a = sqlx::query_as::<_, (i64,)>("SELECT COUNT(*) FROM obs_account")
            .fetch_one(&self.pool).await.map(|(n,)| n).unwrap_or(0);
        t + a
    }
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

    #[tokio::test]
    async fn store_roundtrip() {
        let store = ConfigStore::open("sqlite::memory:").await.unwrap();
        let c = store.load().await.unwrap();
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
        store.save(&cfg).await.unwrap();
        let back = store.load().await.unwrap();
        assert_eq!(back.accounts.len(), 1);
        assert_eq!(back.accounts[0].tag(), "autopt:acct:a1");
    }

    #[tokio::test]
    async fn obs_insert_and_count() {
        let store = ConfigStore::open("sqlite::memory:").await.unwrap();
        assert_eq!(store.count_obs().await, 0);
        store
            .insert_obs_torrent(100, "a1", "t9", 20 * 1_073_741_824, 3, 40, "free", 9000, false, 500, 1234, 800)
            .await
            .unwrap();
        store.insert_obs_account(100, "a1", 1000, 500, 12.5, 7).await.unwrap();
        assert_eq!(store.count_obs().await, 2); // 1 torrent + 1 account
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
