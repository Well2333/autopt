//! 配置模型与持久化（v2 以账号为核心，spec 2026-06-27）。
//! 凭据以**明文**存于 `config.yaml`（不再加密、不再生成 master.key）；无运行态台账。

use anyhow::Context;
use autopt_core::rules::RuleSet;
use autopt_core::scope::ManagementScope;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
    /// 养号偏好「浮动自适应」常量：随上行利用率/做种成熟度自动调权重·严格度·配额。默认启用。
    #[serde(default)]
    pub adaptive: autopt_core::adaptive::AdaptiveConsts,
    /// 本地观测（实验性）：是否开启逐种/账号采样写入独立库。默认关。
    #[serde(default)]
    pub observation: ObservationConfig,
    /// 文件日志设置（logroller：本地时区日切 + xz 压缩 + 留存）。
    #[serde(default)]
    pub logging: LoggingConfig,
    /// 自动更新设置。
    #[serde(default)]
    pub update: UpdateConfig,
    /// WebUI/API 访问令牌（明文）。所有 `/api/*`（除 `/api/health`）须携带它（`Authorization: Bearer <token>`
    /// 或 `?token=`）。空=启动时自动生成并写回 `config.yaml`；绝不出现在 WebUI 响应里（仅回 `has_api_token`）。
    #[serde(default)]
    pub api_token: String,
}

/// 本地观测（实验性功能）。开启后逐小时把在管种/账号快照写入 `data/observations.db`，无限保留，
/// 供日后离线分析/调 `tuning`。**不保证有效**。默认关闭、关时不建库。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservationConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 采样计划（cron，6 段含秒）。默认每小时 `0 0 * * * *`。（G1：定时任务一律 cron 驱动。）
    #[serde(default = "default_sample_cron")]
    pub sample_cron: String,
}

impl Default for ObservationConfig {
    fn default() -> Self {
        ObservationConfig { enabled: false, sample_cron: default_sample_cron() }
    }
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
    /// 检测计划（cron，6 段含秒）。默认每 6 小时 `0 0 */6 * * *`。（G1：定时任务一律 cron 驱动。）
    #[serde(default = "default_check_cron")]
    pub check_cron: String,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        UpdateConfig { auto_check: true, check_cron: default_check_cron() }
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
    /// 仪表盘下载器卡片「近一段时间下/上行均速」的三个平滑时间窗（秒）。默认 [T1(10)、300(5分钟)、3600(1小时)]。
    /// 每个窗下限 = t1_secs（不能低于采样间隔,否则均值无意义）,上限 3600。
    #[serde(default = "d_dash_wins")]
    pub dashboard_speed_windows_secs: Vec<u64>,
    /// 账号资料（分享率/上传下载量）刷新计划（cron，6 段含秒）。默认每 5 分钟 `0 */5 * * * *`。
    /// 打站点 API，勿设过频。（G1：定时任务一律 cron 驱动；T1/T2/T3 为高频采样间隔故保留秒数。）
    #[serde(default = "default_profile_cron")]
    pub profile_cron: String,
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
            dashboard_speed_windows_secs: d_dash_wins(),
            profile_cron: default_profile_cron(),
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
            // 每个展示均速窗口夹到 [t1, 3600]（不能低于采样间隔）；空则回退默认三档。
            dashboard_speed_windows_secs: {
                let t1 = self.t1_secs.clamp(1, 60);
                let mut v: Vec<u64> = self
                    .dashboard_speed_windows_secs
                    .iter()
                    .map(|w| (*w).clamp(t1, 3600))
                    .collect();
                if v.is_empty() {
                    v = d_dash_wins();
                }
                v
            },
            profile_cron: self.profile_cron.clone(),
        }
    }
}

fn default_profile_cron() -> String {
    "0 */5 * * * *".into()
}
fn default_sample_cron() -> String {
    "0 0 * * * *".into()
}
fn default_check_cron() -> String {
    "0 0 */6 * * *".into()
}
fn default_summary_cron() -> String {
    "0 0 */6 * * *".into()
}
fn d_t1() -> u64 {
    10
}
fn d_dash_wins() -> Vec<u64> {
    vec![10, 300, 3600]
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
    /// 命名隧道 token（明文）；空=用 trycloudflare 临时隧道。
    #[serde(default)]
    pub named_token: String,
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
    /// 深挖扫描 cron（低频翻页挖大免费/冷门魔力种；`scan_cron` 退化为浅扫追新）。
    /// 空字符串/非法 cron = 关闭拆分：不排深挖任务，浅扫轮回退历史全量 pass 集。
    /// 默认每 2 小时第 37 分（错开浅扫的 :00/:15/:30/:45 时点，避免同 tick 叠发搜索撞限频）。
    #[serde(default = "default_deep_scan_cron")]
    pub deep_scan_cron: String,
    /// 深挖翻页数（免费·按体积降序 p1..N，每页 100）。夹 [1,10]。默认 3（覆盖前 300 个大免费种）。
    #[serde(default = "default_deep_scan_pages")]
    pub deep_scan_pages: u32,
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
    /// 仪表盘「同站做种」括号内明细的显示模板（**按站点类型自定义**，不同站点计数含义/侧重不同）。
    /// 占位符：`{total}` `{cap}` `{managed}` `{nonmanaged}` `{managed_official}` `{managed_regular}`
    /// `{nonmanaged_official}` `{nonmanaged_regular}`。空=不显示括号明细。
    #[serde(default = "default_seed_count_template")]
    pub seed_count_template: String,
    /// 全站限免（site-wide free）窗口 + 激进抢种常量。**按站点类型独立**——限免是**单个站点**的事件，
    /// 不同站点各有各的窗口，绝不能共用（放 global 会导致多站点被一起当限免）。**默认关闭**。
    #[serde(default)]
    pub free_window: autopt_core::free_window::FreeWindowConsts,
}

fn default_paid_min_surplus_gb() -> f64 {
    100.0
}

fn default_deep_scan_cron() -> String {
    "0 37 */2 * * *".into()
}
fn default_deep_scan_pages() -> u32 {
    3
}

fn default_seed_count_template() -> String {
    "官方 {managed_official} · 非官方 {managed_regular} · 非托管官方 {nonmanaged_official} · 非托管非官方 {nonmanaged_regular}".into()
}

fn default_site_types() -> Vec<SiteTypeConfig> {
    vec![SiteTypeConfig {
        kind: "mteam".into(),
        api_base: None,
        scan_cron: default_scan_cron(),
        deep_scan_cron: default_deep_scan_cron(),
        deep_scan_pages: default_deep_scan_pages(),
        reclaim_cron: default_reclaim_cron(),
        monitor_cron: default_monitor_cron(),
        // m-team 默认无 H&R 规则：最小做种时长与目标分享率均为 0 ⇒ 种子始终满足 HnR、
        // 不被回收阻塞。需要 H&R 的站点可在站点类型里另设。
        hnr_min_seed_secs: 0,
        hnr_target_ratio: 0.0,
        use_proxy: false,
        seed_count_template: default_seed_count_template(),
        free_window: autopt_core::free_window::FreeWindowConsts::default(),
    }]
}

// ===================== 账号（核心单元） =====================

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountConfig {
    pub id: String,
    pub kind: String, // 站点类型
    /// 站点 API Key（明文存盘）。
    #[serde(default)]
    pub api_key: String,
    /// cron 覆盖（None=继承站点类型默认）。
    #[serde(default)]
    pub scan_cron: Option<String>,
    /// 深挖扫描 cron 覆盖（None=继承站点类型默认；空字符串=本账号关闭深挖拆分）。
    #[serde(default)]
    pub deep_scan_cron: Option<String>,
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
    /// H&R **达标分享率**（做种约束）：做种到此分享率即视为满足 H&R、可回收。None=继承站点类型默认。
    /// （原 `target_ratio`，G3 正名以区别于「下载消耗保护」的 `paid_min_ratio`。）
    #[serde(default, alias = "target_ratio")]
    pub hnr_target_ratio: Option<f64>,
    #[serde(default)]
    pub allow_break_hnr: bool,
    /// 是否允许下载**非免费**种子（会消耗下载量）。**默认 false**：任何增加下载量的行为不默认开启。
    /// 开启后才会下载非免费的官方种等；并受 `paid_min_ratio` 保护分享率下限保护。
    #[serde(default)]
    pub allow_paid_download: bool,
    /// **保护分享率下限**（下载消耗保护，**纯账号级**，无站点默认）：账号当前分享率跌破此值即暂停全部
    /// 非免费种下载（仅 >0 时生效）。默认 0（不设下限）。（原 `min_ratio`。）
    #[serde(default, alias = "min_ratio")]
    pub paid_min_ratio: f64,
    /// 付费下载的**上传冗余下限**（GiB，规则1.5）：账号累计上传超出累计下载此值以上才允许付费下载。
    /// 分享率之外的绝对量安全垫（高分享率但基数小的新号经不起一个大付费种冲击）。默认 100。0=不启用。
    #[serde(default = "default_paid_min_surplus_gb")]
    pub paid_min_surplus_gb: f64,
    /// 加种配额：上行类占比 %（0–100，余下为魔力类）。0=禁用刷上行；100=禁用刷魔力。
    /// `auto_tune` 开时由浮动自适应 κ 实时驱动（滑条只读显示当前档）；关时为手动值。
    /// 容错反序列化：缺失或显式 `null`（历史遗留值）→ 默认 50。
    #[serde(default = "default_upload_share", deserialize_with = "de_upload_share")]
    pub upload_share: u8,
    /// 推荐向导筛选严格度 0–100（0=宽松/量多，100=严格/质量高）。仅用于「应用推荐」生成规则。
    #[serde(default = "default_strictness")]
    pub recommend_strictness: u8,
    /// 养号偏好「自动调节」：开启后由浮动自适应(κ)实时调严格度/配额（像自动换挡），
    /// 上面两个滑条变为只读显示当前档位；关闭则手动拖动+应用。默认开启。
    #[serde(default = "yes")]
    pub auto_tune: bool,
    #[serde(default = "default_max_add")]
    pub max_add_per_cycle: u32,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// 是否下载成人区种子（**纯账号级**，无站点默认）。默认关。
    #[serde(default)]
    pub include_adult: bool,
    /// 下设的若干下载器（嵌套，1:1 归属本账号）。
    #[serde(default)]
    pub downloaders: Vec<DownloaderConfig>,
}

impl AccountConfig {
    /// 上行类配额占比 [0,100]。
    pub fn upload_share(&self) -> u8 {
        self.upload_share.min(100)
    }
    /// 把**指定总量** total 用 upload_share 拆成 (上行配额, 魔力配额)。某档为 0 即该类禁用。
    /// total 应为**本轮有效** max_add（全站限免时为放大后的 `o.max_add`，否则为 `max_add_per_cycle`），
    /// 否则限免的加种放大会被基准配额静默压回（历史回归）。
    pub fn quota_split_total(&self, total: u32, share: u8) -> (u32, u32) {
        // u64 防溢出；四舍五入。
        let up = (((total as u64) * (share.min(100) as u64) + 50) / 100) as u32;
        let up = up.min(total);
        (up, total - up)
    }
    /// 解析有效 cron（账号覆盖优先，否则站点类型默认）。
    pub fn scan_cron<'a>(&'a self, st: &'a SiteTypeConfig) -> &'a str {
        self.scan_cron.as_deref().unwrap_or(&st.scan_cron)
    }
    /// 深挖扫描有效 cron（账号覆盖优先）。空串=关闭拆分。
    pub fn deep_scan_cron<'a>(&'a self, st: &'a SiteTypeConfig) -> &'a str {
        self.deep_scan_cron.as_deref().unwrap_or(&st.deep_scan_cron)
    }
    pub fn reclaim_cron<'a>(&'a self, st: &'a SiteTypeConfig) -> &'a str {
        self.reclaim_cron.as_deref().unwrap_or(&st.reclaim_cron)
    }
    pub fn monitor_cron<'a>(&'a self, st: &'a SiteTypeConfig) -> &'a str {
        self.monitor_cron.as_deref().unwrap_or(&st.monitor_cron)
    }
    pub fn min_seed_secs(&self, st: &SiteTypeConfig) -> i64 {
        self.min_seed_secs.unwrap_or(st.hnr_min_seed_secs)
    }
    /// **生效的**付费保护分享率下限：配置值钳到软件地板 2.0 以上（用户不能设更低；
    /// 存盘值保持原样不改写，仅使用处生效——绝不擅动用户配置）。
    pub fn paid_min_ratio_eff(&self) -> f64 {
        autopt_core::paid_protection::effective_paid_min_ratio(self.paid_min_ratio)
    }
    pub fn hnr_target_ratio(&self, st: &SiteTypeConfig) -> f64 {
        self.hnr_target_ratio.unwrap_or(st.hnr_target_ratio)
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
#[serde(remote = "Self")]
pub struct DownloaderConfig {
    pub id: String,
    pub kind: String, // qbittorrent(唯一受支持后端;transmission 已移除,见 state.rs 弃用分支)
    pub url: String,
    #[serde(default)]
    pub username: String,
    /// 下载器密码（明文存盘）。
    #[serde(default)]
    pub password: String,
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
    /// 种子偏好：均衡(默认)/偏好上行/仅上行/偏好魔力/仅魔力。「仅」类硬性拒收另一类型新种。
    #[serde(default)]
    pub preference: DownloaderPreference,
    /// 托管持仓总数上限。None=按队列/连接设置和观察周期推导；Some(0)=明确不限。
    #[serde(default)]
    pub max_managed_torrents: Option<usize>,
    /// 仅上行基础观察期（默认 6 小时），实际窗口受空间/队列/上行压力与贡献调整。
    #[serde(default = "default_upload_idle_secs")]
    pub upload_idle_secs: u64,
    /// 无有效上传的最终退出期限，默认 48 小时；含策略暂存/原生排队，人工暂停仍保护。
    #[serde(default = "default_upload_max_idle_secs")]
    pub upload_max_idle_secs: u64,
    /// 上传候选池轮换周期，默认 15 分钟；同样用于自动持仓预算。
    #[serde(default = "default_upload_probe_secs")]
    pub upload_probe_secs: u64,
    /// 每新增一个魔力种所需的最小组合边际 B/h，同时作为持仓资源成本。默认 0.02。
    #[serde(default = "default_bonus_gain")]
    pub bonus_min_gain_hourly: f64,
    #[serde(default = "yes")]
    pub paused_on_add: bool,
    /// 「魔力保活」：强制做种(绕过队列)魔力最高的 N 个**低上传**在管做种，防其被下载器排队停种丢魔力。
    /// 0=关闭（默认）。注意：qBit 无每种连接数限制（仅全局），故用下方上传限速 + N 数量本身限制资源。
    #[serde(default)]
    pub force_seed_top_n: u32,
    /// 每个被强制做种种子的上传限速(B/s)，0=不限。压低单种资源/带宽占用（魔力不依赖上传速度）。
    #[serde(default)]
    pub force_seed_upload_limit_bps: u64,
    /// 清理「槽外零魔力零上传僵尸非官方种」：非官方魔力仅前 50 计，排在 50 名外的非官方产零魔力；
    /// 若又长期零上传即纯占空间的僵尸。开启后每轮回收(含 passive、不依赖容量压力)清理这类种，
    /// 在传的一律保住(保上行)、官方/新囤(3天内)/受保护/未满 HnR 全免。默认开启。
    #[serde(default = "yes")]
    pub prune_out_of_slot_regulars: bool,
    /// 按文件可用性优化下载(仅 qBit)。见 [`FileOptimize`]。默认 `Reorder`(rarest-first 重排,对魔力种也安全)。
    #[serde(default)]
    pub file_optimize: FileOptimize,
    #[serde(default = "yes")]
    pub enabled: bool,
}

/// 文件级下载优化强度(仅 qBit 生效;强度递进,用 enum 消灭"关文件却不跑优化器"这类非法组合)。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileOptimize {
    /// 关闭:不碰任何文件优先级。
    Off,
    /// 重排(默认):对所有种按可用性 rarest-first 重排优先级(优先下低可用文件,加速冷门大种完成、更平滑),
    /// **绝不关文件**——对魔力种安全,在 H&R 站也安全(种子照常下满)。
    #[default]
    Reorder,
    /// 重排 + 关高可用文件:在 Reorder 基础上,对「刷上行且下满后也无魔力前途」的种额外关掉高可用文件、
    /// 只下稀缺子集抢上传(小盘刷超容量大包)。**仅无 H&R 站生效**(关文件=永不 100% 完整,H&R 站会重罚)。
    ReorderAndDeselect,
}

impl FileOptimize {
    /// 是否启用优先级重排(Reorder 及以上)。
    pub fn reorder_enabled(&self) -> bool {
        !matches!(self, Self::Off)
    }
    /// 是否允许关闭高可用文件(仅 ReorderAndDeselect)。
    pub fn deselect_enabled(&self) -> bool {
        matches!(self, Self::ReorderAndDeselect)
    }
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

/// 五档收种偏好：统一新种硬过滤、路由权重及有限队列的目标。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloaderPreference {
    UploadOnly,
    PreferUpload,
    #[default]
    Balanced,
    PreferBonus,
    BonusOnly,
}

impl DownloaderPreference {
    pub fn allows_upload(self) -> bool {
        self != Self::BonusOnly
    }
    pub fn allows_bonus(self) -> bool {
        self != Self::UploadOnly
    }
    pub fn weight_bias(self, is_upload: bool) -> f64 {
        match (self, is_upload) {
            (Self::UploadOnly | Self::PreferUpload, true)
            | (Self::BonusOnly | Self::PreferBonus, false) => 2.0,
            (Self::UploadOnly | Self::PreferUpload, false)
            | (Self::BonusOnly | Self::PreferBonus, true) => 0.5,
            _ => 1.0,
        }
    }
    pub fn queue_upload_share(self, account_share: u8) -> u8 {
        match self {
            Self::UploadOnly | Self::PreferUpload => 100,
            Self::BonusOnly | Self::PreferBonus => 0,
            Self::Balanced => account_share.min(100),
        }
    }
    fn strength(self) -> u8 {
        match self {
            Self::UploadOnly | Self::BonusOnly => 2,
            Self::PreferUpload | Self::PreferBonus => 1,
            Self::Balanced => 0,
        }
    }
}

/// 同时兼容 YAML 文件及旧 API 请求。旧 accepts 只在比 preference 更强时覆盖；
/// 同级冲突保留 preference（新配置的唯一权威字段）。序列化不再写 accepts。
fn migrate_downloader_preference(value: &mut serde_json::Value) -> bool {
    let Some(map) = value.as_object_mut() else { return false; };
    let Some(old) = map.remove("accepts") else { return false; };
    let legacy = match old.as_str() {
        Some("upload_only") => DownloaderPreference::UploadOnly,
        Some("bonus_only") => DownloaderPreference::BonusOnly,
        _ => DownloaderPreference::Balanced,
    };
    // 无值或 null 与缺省相同；未知 preference 仍交给正常枚举反序列化报错。
    if map.get("preference").is_none_or(serde_json::Value::is_null) {
        map.insert("preference".into(), serde_json::json!(legacy));
    } else if let Ok(current) = serde_json::from_value::<DownloaderPreference>(map["preference"].clone()) {
        if legacy.strength() > current.strength() {
            map.insert("preference".into(), serde_json::json!(legacy));
        }
    }
    true
}

// remote=Self 让字段及缺省值只有一份定义，custom Deserialize 在进入生成的方法前迁移旧字段。
impl Serialize for DownloaderConfig {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}
impl<'de> Deserialize<'de> for DownloaderConfig {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Value::deserialize(deserializer)?;
        migrate_downloader_preference(&mut value);
        Self::deserialize(value).map_err(serde::de::Error::custom)
    }
}

impl DownloaderConfig {
    pub fn managed_limit(&self) -> usize {
        self.max_managed_torrents.unwrap_or(0)
    }
    pub fn resource_budget(&self, settings: Option<&autopt_downloader::QueueSettings>) -> autopt_core::holdings::ResourceBudget {
        let pool = settings.filter(|q| q.enabled).and_then(|q| match (q.max_active, q.max_uploads) {
            (Some(a), Some(b)) => Some(a.min(b)), (a, b) => a.or(b),
        });
        let mut budget = autopt_core::holdings::resource_budget(pool,
            settings.and_then(|q| q.max_connections), settings.and_then(|q| q.max_connections_per_torrent),
            self.upload_idle_window(), self.upload_probe_window());
        if let Some(explicit) = self.max_managed_torrents { budget.limit = (explicit > 0).then_some(explicit); }
        budget
    }
    pub fn upload_max_idle_window(&self) -> i64 {
        (self.upload_max_idle_secs.clamp(900, 30 * 86400) as i64).max(self.upload_probe_window())
    }
    pub fn upload_probe_window(&self) -> i64 { self.upload_probe_secs.clamp(300, 86400) as i64 }
    pub fn upload_idle_window(&self) -> i64 {
        self.upload_idle_secs.clamp(300, 7 * 86_400) as i64
    }
    pub fn bonus_resource_cost(&self) -> f64 {
        if self.bonus_min_gain_hourly.is_finite() { self.bonus_min_gain_hourly.clamp(0.0, 10.0) } else { default_bonus_gain() }
    }
    /// 是否执行主动（定时）回收。
    pub fn does_active_reclaim(&self) -> bool {
        self.reclaim_strategy == ReclaimStrategy::Active
    }
    /// 是否执行被动（加种时以旧换新）回收——两种策略都含被动。
    pub fn does_passive_reclaim(&self) -> bool {
        true
    }
}

fn default_upload_idle_secs() -> u64 { 21600 }
fn default_upload_max_idle_secs() -> u64 { 172800 }
fn default_upload_probe_secs() -> u64 { 900 }
fn default_bonus_gain() -> f64 { 0.02 }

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
    /// 定期摘要计划（cron，6 段含秒）。默认每 6 小时 `0 0 */6 * * *`（等价旧 21600s）。
    /// （G1：定时任务一律 cron 驱动。旧 `summary_interval_secs` 已移除；旧配置该键被 serde 忽略。）
    #[serde(default = "default_summary_cron")]
    pub summary_cron: String,
}

impl Default for NotificationConfig {
    fn default() -> Self {
        NotificationConfig {
            enabled: true,
            channels: vec![],
            events: Default::default(),
            summary_cron: default_summary_cron(),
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
/// 容错:缺省/显式 null 都落到默认(兼容历史曾把 upload_share 存为 null 的配置)。
fn de_upload_share<'de, D>(d: D) -> Result<u8, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::<u8>::deserialize(d)?.unwrap_or_else(default_upload_share))
}
fn default_strictness() -> u8 {
    50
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
    let mut raw: serde_json::Value = serde_yml::from_str(&text).context("解析 config.yaml")?;
    let mut migrated = false;
    if let Some(accounts) = raw.get_mut("accounts").and_then(serde_json::Value::as_array_mut) {
        for account in accounts {
            if let Some(downloaders) = account.get_mut("downloaders").and_then(serde_json::Value::as_array_mut) {
                for downloader in downloaders {
                    migrated |= migrate_downloader_preference(downloader);
                }
            }
        }
    }
    let cfg: Config = serde_json::from_value(raw.clone()).context("解析 config.yaml")?;
    if migrated {
        let yaml = serde_yml::to_string(&raw).context("序列化收种偏好迁移")?;
        write_yaml_atomic(data_dir, &yaml)?;
    }
    Ok(cfg)
}

/// 保存配置到 `config.yaml`：先把旧文件备份为 `config.yaml.bak`（只留一份），再原子写（temp+rename）。
pub fn save_config(data_dir: &Path, cfg: &Config) -> anyhow::Result<()> {
    let yaml = serde_yml::to_string(cfg).context("序列化配置为 YAML")?;
    write_yaml_atomic(data_dir, &yaml)
}

/// 原子写 `config.yaml`（先备份旧文件为 .bak，再 temp+rename）。
fn write_yaml_atomic(data_dir: &Path, yaml: &str) -> anyhow::Result<()> {
    let path = config_path(data_dir);
    if path.exists() {
        let bak = path.with_extension("yaml.bak");
        let _ = std::fs::copy(&path, &bak);
    }
    let tmp = path.with_extension("yaml.tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp).with_context(|| format!("写入 {}", tmp.display()))?;
    if let Ok(metadata) = std::fs::metadata(&path) {
        file.set_permissions(metadata.permissions())?;
    }
    use std::io::Write;
    file.write_all(yaml.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&tmp, &path).with_context(|| format!("重命名到 {}", path.display()))?;
    Ok(())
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
    #[test]
    fn legacy_preferences_receive_resource_defaults_and_explicit_overrides_survive() {
        let d: DownloaderConfig = serde_json::from_value(serde_json::json!({"id":"test","kind":"qbittorrent","url":"http://fixture", "preference":"prefer_bonus","accepts":"upload_only"})).unwrap();
        assert_eq!(d.managed_limit(), 0);
        assert_eq!(d.resource_budget(None).limit, None);
        assert_eq!(d.upload_max_idle_window(), 172800);
        assert_eq!(d.upload_probe_window(), 900);
        assert_eq!(d.upload_idle_window(), 21600);
        assert_eq!(d.bonus_resource_cost(), 0.02);
        let mut explicit: DownloaderConfig = serde_json::from_value(serde_json::json!({"id":"test","kind":"qbittorrent","url":"http://fixture", "preference":"bonus_only", "max_managed_torrents":0,"upload_idle_secs":0,"bonus_min_gain_hourly":0.0})).unwrap();
        assert_eq!(explicit.managed_limit(), 0);
        assert_eq!(explicit.upload_idle_window(), 300);
        assert_eq!(explicit.bonus_resource_cost(), 0.0);
        explicit.max_managed_torrents = None;
        assert_eq!(explicit.managed_limit(), 0);
    }

    use super::*;

    #[test]
    fn five_preferences_unify_filter_weight_and_queue_goal() {
        use DownloaderPreference::*;
        assert_eq!(Balanced.weight_bias(true), 1.0);
        assert_eq!(Balanced.weight_bias(false), 1.0);
        for p in [UploadOnly, PreferUpload] {
            assert!(p.weight_bias(true) > p.weight_bias(false));
            assert_eq!(p.queue_upload_share(40), 100);
        }
        for p in [BonusOnly, PreferBonus] {
            assert!(p.weight_bias(false) > p.weight_bias(true));
            assert_eq!(p.queue_upload_share(40), 0);
        }
        assert_eq!(Balanced.queue_upload_share(40), 40);
        assert!(UploadOnly.allows_upload() && !UploadOnly.allows_bonus());
        assert!(!BonusOnly.allows_upload() && BonusOnly.allows_bonus());
        for p in [PreferUpload, Balanced, PreferBonus] {
            assert!(p.allows_upload() && p.allows_bonus());
        }
    }

    #[test]
    fn migrates_all_legacy_combinations_stronger_wins_and_roundtrips() {
        use DownloaderPreference::*;
        for preference in [UploadOnly, PreferUpload, Balanced, PreferBonus, BonusOnly] {
            for (accepts, restriction) in [("both", Balanced), ("upload_only", UploadOnly), ("bonus_only", BonusOnly)] {
                let raw = serde_json::json!({"id":"q","kind":"qbittorrent","url":"http://localhost","preference":preference,"accepts":accepts});
                let expected = if restriction.strength() > preference.strength() { restriction } else { preference };
                let dl: DownloaderConfig = serde_json::from_value(raw.clone()).unwrap();
                assert_eq!(dl.preference, expected, "{raw}");
                let yaml = serde_yml::to_string(&raw).unwrap();
                let dl: DownloaderConfig = serde_yml::from_str(&yaml).unwrap();
                assert_eq!(dl.preference, expected);
                let saved = serde_json::to_value(&dl).unwrap();
                assert!(saved.get("accepts").is_none());
                let restored: DownloaderConfig = serde_json::from_value(saved).unwrap();
                assert_eq!(restored.preference, expected);
            }
        }
        let dl: DownloaderConfig = serde_json::from_value(serde_json::json!({"id":"q","kind":"qbittorrent","url":"http://localhost","accepts":"bonus_only"})).unwrap();
        assert_eq!(dl.preference, BonusOnly);
        let dl: DownloaderConfig = serde_json::from_value(serde_json::json!({"id":"q","kind":"qbittorrent","url":"http://localhost"})).unwrap();
        assert_eq!(dl.preference, Balanced);
        assert!(serde_json::from_value::<DownloaderConfig>(serde_json::json!({"id":"q","kind":"qbittorrent","url":"http://localhost","preference":"typo"})).is_err());
    }

    #[test]
    fn legacy_file_migration_preserves_secrets_other_fields_and_runs_once() {
        let dir = std::env::temp_dir().join(format!("autopt_pref_migrate_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let original = "global:\n  api_token: private-test-token\naccounts:\n  - id: a\n    kind: mteam\n    api_key: private-test-api\n    upload_share: 35\n    future_field: retained\n    downloaders:\n      - id: q\n        kind: qbittorrent\n        url: http://localhost\n        password: private-test-pass\n        preference: prefer_upload\n        accepts: bonus_only\n        capacity_cap: 100\n";
        std::fs::write(config_path(&dir), original).unwrap();
        let cfg = load_config(&dir).unwrap();
        assert_eq!(cfg.accounts[0].downloaders[0].preference, DownloaderPreference::BonusOnly);
        assert_eq!(cfg.accounts[0].downloaders[0].password, "private-test-pass");
        assert_eq!(cfg.accounts[0].api_key, "private-test-api");
        assert_eq!(cfg.global.api_token, "private-test-token");
        assert_eq!(std::fs::read_to_string(dir.join("config.yaml.bak")).unwrap(), original);
        let saved = std::fs::read_to_string(config_path(&dir)).unwrap();
        assert!(!saved.contains("accepts:"));
        assert!(saved.contains("future_field: retained"));
        load_config(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(config_path(&dir)).unwrap(), saved);
        assert_eq!(std::fs::read_to_string(dir.join("config.yaml.bak")).unwrap(), original);
        // Validation fails before persisting an invalid migrated configuration.
        let invalid = original.replace("prefer_upload", "typo");
        std::fs::write(config_path(&dir), &invalid).unwrap();
        assert!(load_config(&dir).is_err());
        assert_eq!(std::fs::read_to_string(config_path(&dir)).unwrap(), invalid);
        std::fs::remove_dir_all(&dir).ok();
    }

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
            api_key: "deadbeef".into(),
            scan_cron: None,
            deep_scan_cron: None,
            reclaim_cron: None,
            monitor_cron: None,
            upload_rules: RuleSet::default(),
            bonus_rules: RuleSet::default(),
            retention_rules: RuleSet::default(),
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
        // G1 新 cron 字段默认补齐、合法。
        assert_eq!(c.global.notifications.summary_cron, "0 0 */6 * * *");
        assert_eq!(c.global.update.check_cron, "0 0 */6 * * *");
        assert_eq!(c.global.observation.sample_cron, "0 0 * * * *");
        assert_eq!(c.global.refresh.clamped().profile_cron, "0 */5 * * * *");
        assert!(crate::cronutil::is_valid(&c.global.notifications.summary_cron));
    }

    #[test]
    fn legacy_account_fields_alias_and_default() {
        // G2/G3 兼容：旧字段名/旧值无损读入新 schema（serde alias/default，零迁移代码）。
        let y = "\
accounts:
  - id: a
    kind: mteam
    target_ratio: 1.5
    min_ratio: 2.0
    upload_share: 85
    global: {}
";
        let c: Config = serde_yml::from_str(y).unwrap();
        let a = &c.accounts[0];
        assert_eq!(a.hnr_target_ratio, Some(1.5), "target_ratio→hnr_target_ratio");
        assert_eq!(a.paid_min_ratio, 2.0, "min_ratio→paid_min_ratio(纯账号级 f64)");
        assert_eq!(a.upload_share, 85, "upload_share 原样读入");
        // 旧 summary_interval_secs 键被忽略、不报错。
        let y2 = "global:\n  notifications:\n    summary_interval_secs: 9999\naccounts: []\n";
        let c2: Config = serde_yml::from_str(y2).unwrap();
        assert_eq!(c2.global.notifications.summary_cron, "0 0 */6 * * *");
        // upload_share 缺省 → 默认 50。
        let y3 = "accounts:\n  - id: b\n    kind: mteam\n";
        let c3: Config = serde_yml::from_str(y3).unwrap();
        assert_eq!(c3.accounts[0].upload_share, 50);
        // 历史遗留:upload_share 显式 null + 已废弃 objective 键 → 容错落默认、objective 被忽略。
        let y4 = "accounts:\n  - id: c\n    kind: mteam\n    objective: max_bonus\n    upload_share: null\n";
        let c4: Config = serde_yml::from_str(y4).unwrap();
        assert_eq!(c4.accounts[0].upload_share, 50, "null upload_share 容错→50");
    }

    #[test]
    fn cron_inheritance() {
        let st = &default_site_types()[0];
        let acct = AccountConfig {
            id: "a".into(),
            kind: "mteam".into(),
            api_key: String::new(),
            scan_cron: Some("0 0 * * * *".into()),
            deep_scan_cron: None,
            reclaim_cron: None,
            monitor_cron: None,
            upload_rules: RuleSet::default(),
            bonus_rules: RuleSet::default(),
            retention_rules: RuleSet::default(),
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
        assert_eq!(acct.scan_cron(st), "0 0 * * * *"); // 覆盖
        assert_eq!(acct.reclaim_cron(st), st.reclaim_cron); // 继承
    }

    #[test]
    fn same_ip_detection() {
        let mut cfg = Config::default();
        let mk = |id: &str, url: &str| AccountConfig {
            id: id.into(),
            kind: "mteam".into(),
            api_key: String::new(),
            scan_cron: None,
            deep_scan_cron: None,
            reclaim_cron: None,
            monitor_cron: None,
            upload_rules: RuleSet::default(),
            bonus_rules: RuleSet::default(),
            retention_rules: RuleSet::default(),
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
            downloaders: vec![DownloaderConfig {
                id: "d".into(),
                kind: "qbittorrent".into(),
                url: url.into(),
                username: String::new(),
                password: String::new(),
                capacity_cap: None,
                save_path: None,
                category: None,
                management_scope: ManagementScope::default(),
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
