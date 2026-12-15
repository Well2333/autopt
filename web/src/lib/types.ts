// ============================================================
// autopt v2 — account-centric data model
// 3 levels: Global (infra) → Site-types (per-kind defaults) → Accounts (养号 core),
// each account OWNS nested downloaders.
// ============================================================

// ===== shared enums =====
export type ScopeMode = 'by_tag' | 'by_path' | 'by_tag_and_path' | 'off';
export type DownloaderKind = 'qbittorrent';

export interface ManagementScope {
  mode: ScopeMode;
  prefixes?: string[];
}

// ===== Rules =====
export type RuleOp = 'eq' | 'ne' | 'lt' | 'le' | 'gt' | 'ge' | 'contains';
export type Combine = 'and' | 'or';

export interface Condition {
  field: string;
  op: RuleOp;
  value: string;
}

export interface Rule {
  name: string;
  conditions: Condition[];
  combine: Combine;
  rhai: string | null;
  enabled: boolean;
}

export interface RuleSet {
  rules: Rule[];
}

export interface SchemaField {
  name: string;
  type: string;
  desc: string;
  example: string;
  /** 值单位提示："secs" | "bytes" | "gib" | "count" | "" */
  unit?: string;
  /** 有限取值集合（如 bool、折扣枚举），前端渲染为下拉 */
  options?: string[];
}

export interface RulesSchema {
  fields: SchemaField[];
  usage: string;
  ai_prompt_template: string;
}

export interface DryRunSample {
  torrent_id: string;
  name: string;
  size_gb: number;
  is_free: boolean;
  seeders: number;
  leechers: number;
  discount?: string;
  upload_multiplier?: number;
  free_remaining_secs?: number;
  detail_url?: string | null;
  matched: boolean;
  reason: string;
}

export interface DryRunResult {
  sample: DryRunSample[];
}

// ===== 养号偏好推荐 =====
export interface Recommendation {
  upload_rules: RuleSet;
  bonus_rules: RuleSet;
  max_add_per_cycle: number;
  note: string;
  capacity_gb: number;
  /** 下载带宽 MB/s（字节制，读自下载器限速）——决定每轮加种数。 */
  download_mbs?: number;
  /** 是否从下载器读到下载限速；false=按默认值估算。 */
  bandwidth_known?: boolean;
}

// ===== Config: Downloader (nested in account) =====
export interface DownloaderCfg {
  id: string;
  kind: DownloaderKind;
  url: string;
  username: string;
  /** redacted marker; plaintext `password` is sent only on change */
  has_password?: boolean;
  /** plaintext, only present when the user enters a new secret */
  password?: string;
  capacity_cap: number | null;
  save_path: string | null;
  category: string | null;
  management_scope: ManagementScope;
  weight: number;
  /** 额外缓存容量（字节）：常规加种以容量上限为目标；仅当空间已满且旧种都未达 H&R 无法回收时，
   *  允许临时超出上限、借这部分空间先收一个高价值突发新种，之后回收会把总量压回上限内。 */
  extra_buffer_bytes: number;
  /** 回收策略（始终启用其一）：passive=仅被动以旧换新；active=主动(含被动)。 */
  reclaim_strategy: ReclaimStrategy;
  /** 收种偏好：统一新种收取、分配权重和有限队列目标；“仅”类拒收另一类新种。 */
  preference: DownloaderPreference;
  max_managed_torrents: number | null;
  upload_idle_secs: number;
  upload_max_idle_secs: number;
  upload_probe_secs: number;
  bonus_min_gain_hourly: number;
  paused_on_add: boolean;
  /** 魔力保活：强制做种魔力最高的 N 个低上传种(绕过队列),0=关闭。 */
  force_seed_top_n: number;
  /** 每个被强制做种种子的上传限速(B/s),0=不限。 */
  force_seed_upload_limit_bps: number;
  /** 按文件可用性优化下载(仅 qBit):off=关；reorder=rarest-first 重排(默认,对魔力种安全)；
   *  reorder_and_deselect=额外对无魔力前途的上行种关高可用文件(仅无 H&R 站)。 */
  file_optimize?: FileOptimize;
  /** 回收时(含被动、不依赖容量压力)自动清理「排在非官方魔力前 50 名之外且长期零上传」的僵尸种。默认开。 */
  prune_out_of_slot_regulars: boolean;
  enabled: boolean;
}

export type FileOptimize = 'off' | 'reorder' | 'reorder_and_deselect';

export type ReclaimStrategy = 'passive' | 'active';

export type DownloaderPreference = 'upload_only' | 'prefer_upload' | 'balanced' | 'prefer_bonus' | 'bonus_only';

// ===== Config: Account (the core 养号 unit) =====
export interface AccountCfg {
  id: string;
  kind: string;
  /** redacted marker; plaintext `api_key` sent only on change */
  has_api_key?: boolean;
  /** plaintext, only present when the user enters a new key */
  api_key?: string;

  // schedule — null = inherit site-type default
  scan_cron: string | null;
  /** 深挖扫描 cron；null = 继承站点类型；空串 = 本账号关闭拆分。 */
  deep_scan_cron: string | null;
  reclaim_cron: string | null;
  monitor_cron: string | null;

  /** 刷上行准入规则（仅添加阶段）。 */
  upload_rules: RuleSet;
  /** 刷魔力准入规则（仅添加阶段）。 */
  bonus_rules: RuleSet;
  retention_rules: RuleSet;

  // HnR — null = inherit site-type default
  min_seed_secs: number | null;
  /** 达标分享率（H&R 满足门槛）；null = 继承站点默认 hnr_target_ratio。 */
  hnr_target_ratio: number | null;
  allow_break_hnr: boolean;
  /** 是否允许下载非免费种（消耗下载量）。默认 false，需用户显式开启。 */
  allow_paid_download: boolean;
  /** 保护分享率下限（账号级、无站点默认）：账号分享率跌破即暂停全部非免费下载（保留上传）。0 = 不设下限。默认 0。 */
  paid_min_ratio: number; // 软件强制下限 2.0：低于 2 的存档值按 2 生效
  /** 付费下载的上传冗余下限(GiB)：U-D 须严格大于此值才允许付费下载。0=不启用。默认 100。 */
  paid_min_surplus_gb: number;

  /** 加种配额：上行类占比 %（0–100，余下为魔力类）。默认 50；0=硬禁上行；100=硬禁魔力。
   *  auto_tune 开启时由后端自适应实时驱动，此值仅作手动模式下的配额。 */
  upload_share: number;
  /** 推荐向导筛选严格度 0–100（0=宽松/量多，100=严格/质量高）。 */
  recommend_strictness: number;
  /** 养号偏好「自动调节」：开启则由浮动自适应实时调严格度/配额（滑条只读显示档位）。默认开。 */
  auto_tune: boolean;
  max_add_per_cycle: number;
  enabled: boolean;
  /** 是否下载成人区（账号级、无站点默认）。默认 false。 */
  include_adult: boolean;

  downloaders: DownloaderCfg[];
}

// ===== Config: Site-type (per-kind defaults) =====
export interface SiteTypeCfg {
  kind: string;
  api_base: string | null;
  scan_cron: string;
  /** 深挖扫描 cron（低频翻页挖大免费/冷门魔力种）；空字符串 = 关闭拆分（scan_cron 回退全量扫描）。 */
  deep_scan_cron: string;
  /** 深挖翻页数（1..10）。 */
  deep_scan_pages: number;
  reclaim_cron: string;
  monitor_cron: string;
  hnr_min_seed_secs: number;
  hnr_target_ratio: number;
  use_proxy: boolean;
  /** 仪表盘「同站做种」括号明细模板（占位符 {managed_official} 等）。 */
  seed_count_template?: string;
  /** 全站限免窗口（**按站点类型独立**：限免是单个站点的事件，多站点各有各的窗口）。 */
  free_window?: FreeWindowCfg;
}

// ===== Config: Global =====
export interface NetworkScopes {
  telegram: boolean;
  site: boolean;
  downloader: boolean;
  webhook: boolean;
  bark: boolean;
  ntfy: boolean;
  smtp: boolean;
  update: boolean;
}

export interface NetworkConfig {
  proxy_url: string | null;
  scopes: NetworkScopes;
}

export interface TunnelConfig {
  named_hostname: string;
  /** redacted marker; plaintext `named_token` sent only on change */
  has_named_token?: boolean;
  /** plaintext, only present when the user enters a new token */
  named_token?: string;
}

export type Severity = 'info' | 'warning' | 'error';

export interface NotifyChannel {
  id: string;
  kind: string;
  enabled: boolean;
  settings: Record<string, unknown>;
}

export interface NotifyEventRule {
  enabled: boolean;
  channels: string[];
  min_severity: Severity;
  title_template?: string | null;
  body_template?: string | null;
}

export interface NotifyConfig {
  enabled: boolean;
  channels: NotifyChannel[];
  events: Record<string, NotifyEventRule>;
  /** 定期摘要推送计划（6 段 cron）。默认每 6 小时。 */
  summary_cron: string;
}

export interface RefreshConfig {
  t1_secs: number;
  t2_secs: number;
  t3_secs: number;
  site_secs: number;
  ema_window_secs: number;
  upload_saturation_pct: number;
  dashboard_speed_windows_secs: number[];
  /** 账号资料（做种魔力/分享率等）刷新计划（6 段 cron）。默认每 5 分钟。 */
  profile_cron: string;
}

/** 选种/推荐「预算」调参（运行期可改、无需重编译）。默认值=历史硬编码值。
 *  开发者向：UI 默认不展示，仅经 GET/PUT /api/config 原样往返保留。 */
export interface RecommendTuning {
  add_mbs_per_unit: number;
  add_min: number;
  add_max: number;
  add_strictness_cut: number;
  up_completed_base: number;
  up_completed_span: number;
  up_free_hours_base: number;
  up_free_hours_span: number;
  up_size_frac_base: number;
  up_size_frac_cut: number;
  up_size_min: number;
  up_size_max: number;
  comp_k_base: number;
  comp_k_cut: number;
  bn_free_hours_base: number;
  bn_free_hours_span: number;
  bn_size_frac: number;
  bn_size_min: number;
  bn_size_max: number;
  bonus_rank_base: number;
  bonus_rank_cut: number;
  up_quantile_max: number;
  margin_base: number;
  margin_span: number;
  min_portfolio: number;
  /** 在途消化视界（小时），1..48。默认 4。 */
  inflight_horizon_hours: number;
}

/** 实验功能 · 本地观测：逐小时把在管种快照写入独立 data/observations.db，离线分析调参用。 */
export interface ObservationConfig {
  enabled: boolean;
  /** 快照采样计划（6 段 cron）。默认每小时。 */
  sample_cron: string;
}

/** 日志输出配置。 */
export interface LoggingConfig {
  /** error / warn / info / debug / trace；默认 info。 */
  level: string;
  /** 保留的轮转日志文件数。 */
  keep_files: number;
  /** xz / gzip / none。 */
  compression: string;
  /** xz 压缩级别 0–9（仅 compression=xz 时有意义）。 */
  xz_level: number;
  /** 日志时间戳时区："local" 或形如 "+09:00" 的偏移。 */
  timezone: string;
}

/** 软件更新配置。 */
export interface UpdateConfig {
  /** 启动/定期自动检查新版本。 */
  auto_check: boolean;
  /** 自动检查计划（6 段 cron）。默认每 6 小时。 */
  check_cron: string;
}

export interface GlobalConfig {
  network: NetworkConfig;
  notifications: NotifyConfig;
  tunnel: TunnelConfig;
  refresh?: RefreshConfig;
  /** 推荐/准入调参；前端不编辑，仅原样往返（避免存配置时丢字段）。 */
  tuning?: RecommendTuning;
  /** 实验功能 · 本地观测（默认关）。 */
  observation?: ObservationConfig;
  /** 日志配置。 */
  logging?: LoggingConfig;
  /** 更新配置。 */
  update?: UpdateConfig;
}

/** 一个 free 时间窗（unix 秒，[start,end)）。 */
export interface FreeTimeRange {
  start: number;
  end: number;
}

/** 全站限免配置。UI 编辑 enabled + windows（+发现页数）；其余激进常量原样往返、真实窗口期联调。 */
export interface FreeWindowCfg {
  enabled: boolean;
  windows: FreeTimeRange[];
  discover_pages?: number;
  bonus_pull?: number;
  strictness_mult?: number;
  strictness_floor?: number;
  share_cap?: number;
  add_mult?: number;
  add_cap?: number;
}

// ===== Top-level config =====
export interface Config {
  global: GlobalConfig;
  site_types: SiteTypeCfg[];
  accounts: AccountCfg[];
  same_ip_warnings: string[];
}

// ===== Dashboard =====
export interface ProfileStatus {
  uploaded: number;
  downloaded: number;
  ratio: number;
  bonus: number;
}

export interface DashboardDownloader {
  queue?: { enabled: boolean; max_downloads: number | null; max_uploads: number | null; max_active: number | null; ignore_slow: boolean; max_connections?: number | null; max_connections_per_torrent?: number | null } | null;
  managed_budget?: { limit: number | null; active_pool: number | null; rounds: number } | null;
  managed_budget_source?: string;
  upload_max_idle_secs?: number | null;
  queue_checked_at?: number;
  queue_error?: boolean;
  tracker_health?: { status: 'working' | 'dns_error' | 'network_error' | 'unknown'; checked_at: number; sampled: number; failed: number; query_error: boolean } | null;
  queue_held?: number;
  id: string;
  free: number | null;
  used: number;
  count: number;
  capacity_cap: number | null;
  weight: number;
  reclaim_strategy: ReclaimStrategy;
  /** 多档平滑下/上行均速（字节/秒），与 dashboard.speed_windows_secs 一一对应。 */
  avg_dl: number[];
  avg_up: number[];
}

export interface DashboardTaskTiming {
  /** unix secs, 0 = unknown / not yet run */
  last: number;
  /** unix secs, 0 = unknown */
  next: number;
}

export interface DashboardAccount {
  id: string;
  kind: string;
  profile: ProfileStatus | null;
  managed_count: number;
  /** 同站但非 autopt 托管（用户自有）的做种数：不计空间、绝不触碰，但计入魔力/50 上限。 */
  nonmanaged_same_site?: number;
  /** 站点基础做种魔力计数上限（m-team=50）。 */
  seed_cap?: number;
  /** 官方/非官方拆分计数（托管 + 非托管同站）。 */
  seed_counts?: {
    managed_official: number;
    managed_regular: number;
    nonmanaged_official: number;
    nonmanaged_regular: number;
  };
  /** 「同站做种」括号内明细的显示模板（按站点类型可配置，占位符见后端）。 */
  seed_count_template?: string;
  downloaders: DashboardDownloader[];
  scan: DashboardTaskTiming;
  reclaim: DashboardTaskTiming;
  /** 「浮动自适应」当前档位（开启自动调节时存在）；供滑条实时回显。 */
  adaptive?: AdaptiveSnapshot | null;
}

/** 自动调节(浮动自适应)实时档位快照。 */
export interface AdaptiveSnapshot {
  kappa: number;
  upload_share: number;
  strictness: number;
  up_util: number | null;
}

export interface Dashboard {
  server_now: number;
  accounts: DashboardAccount[];
  /** 累计已添加做种数（全历史）。 */
  added_total?: number;
  /** 累计已删除（回收）做种数（全历史）。 */
  deleted_total?: number;
  /** 本地长期观测样本累计条数（用于后续数据分析/调参）。 */
  obs_total?: number;
  /** 下载器卡片各档均速的平滑窗口（秒，与 avg_dl/avg_up 一一对应）。 */
  speed_windows_secs?: number[];
}

// ===== Torrents =====
export interface ManagedView {
  account_id: string;
  downloader_id: string;
  info_hash: string;
  torrent_id: string;
  site_id: string;
  name: string;
  save_path: string;
  state: string;
  size_bytes: number;
  size_gb: number;
  uploaded_bytes: number;
  upload_speed: number;
  upload_per_gb: number;
  ratio: number;
  target_ratio: number;
  seeding_secs: number;
  min_seed_secs: number;
  idle_secs: number;
  seeders: number;
  leechers: number;
  is_free: boolean;
  discount: string;
  free_remaining_secs: number;
  detail_url?: string | null;
  hnr_satisfied: boolean;
  protected: boolean;
  official?: boolean;
  /** site_extra.tags: autopt 折扣档/来源/状态标签，供筛选。 */
  site_extra: Record<string, unknown>;
}

// ===== Reclaim preview =====
export interface ReclaimPreviewItem {
  account_id: string;
  downloader_id: string;
  info_hash: string;
  name: string;
  size_bytes: number;
  value_per_gb: number;
  reason: string;
  would_delete: boolean;
}

// ===== Cron preview =====
export interface CronPreview {
  valid: boolean;
  next: number[];
}

// ===== Notifications schema =====
export interface NotifyEventVar {
  name: string;
  desc: string;
}

export interface NotifyEventSchema {
  id: string;
  label: string;
  /** 该事件用途的一句话说明。 */
  desc: string;
  /** 未配置时的默认开关（与后端一致）。 */
  default_enabled: boolean;
  /** 事件自然严重级。 */
  default_severity: Severity;
  default_title: string;
  default_body: string;
  vars: NotifyEventVar[];
}

export interface ChannelKindSchema {
  kind: string;
  label: string;
  fields: string[];
  secrets: string[];
}

export interface NotifySchema {
  events: NotifyEventSchema[];
  channel_kinds: ChannelKindSchema[];
}

// ===== Events / Audit =====
export interface LogEvent {
  ts: number;
  level: 'info' | 'warn' | 'error' | 'debug' | string;
  msg: string;
}

export interface AuditEntry {
  ts: number;
  kind: string;
  detail: string;
}

// ===== Meta / Update =====
export interface UpdateStatus {
  current: string;
  latest: string | null;
  available: boolean;
  /** unix secs of last check, 0 = never */
  checked_at: number;
  error: string | null;
}

export interface Meta {
  version: string;
  github_url: string;
  update: UpdateStatus;
}
