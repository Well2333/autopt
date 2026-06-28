// ============================================================
// autopt v2 — account-centric data model
// 3 levels: Global (infra) → Site-types (per-kind defaults) → Accounts (养号 core),
// each account OWNS nested downloaders.
// ============================================================

// ===== shared enums =====
export type ScopeMode = 'by_tag' | 'by_path' | 'by_tag_and_path' | 'off';
export type DownloaderKind = 'qbittorrent' | 'transmission';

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
  paused_on_add: boolean;
  enabled: boolean;
}

export type ReclaimStrategy = 'passive' | 'active';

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
  reclaim_cron: string | null;
  monitor_cron: string | null;

  /** 刷上行准入规则（仅添加阶段）。 */
  upload_rules: RuleSet;
  /** 刷魔力准入规则（仅添加阶段）。 */
  bonus_rules: RuleSet;
  retention_rules: RuleSet;

  // HnR — null = inherit site-type default
  min_seed_secs: number | null;
  target_ratio: number | null;
  allow_break_hnr: boolean;

  /** 加种配额：上行类占比 %（0–100，余下为魔力类）。0=禁用刷上行；100=禁用刷魔力。 */
  upload_share: number;
  /** 推荐向导筛选严格度 0–100（0=宽松/量多，100=严格/质量高）。 */
  recommend_strictness: number;
  max_add_per_cycle: number;
  enabled: boolean;
  /** 是否下载成人区；null=继承站点类型默认（默认关）。 */
  include_adult?: boolean | null;

  downloaders: DownloaderCfg[];
}

// ===== Config: Site-type (per-kind defaults) =====
export interface SiteTypeCfg {
  kind: string;
  api_base: string | null;
  scan_cron: string;
  reclaim_cron: string;
  monitor_cron: string;
  hnr_min_seed_secs: number;
  hnr_target_ratio: number;
  use_proxy: boolean;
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
  summary_interval_secs: number;
}

export interface RefreshConfig {
  t1_secs: number;
  t2_secs: number;
  t3_secs: number;
  site_secs: number;
  ema_window_secs: number;
  upload_saturation_pct: number;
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
}

/** 实验功能 · 本地观测：逐小时把在管种快照写入独立 data/observations.db，离线分析调参用。 */
export interface ObservationConfig {
  enabled: boolean;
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
  id: string;
  free: number | null;
  used: number;
  count: number;
  capacity_cap: number | null;
  weight: number;
  reclaim_strategy: ReclaimStrategy;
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
  downloaders: DashboardDownloader[];
  scan: DashboardTaskTiming;
  reclaim: DashboardTaskTiming;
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
