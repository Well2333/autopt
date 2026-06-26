// ===== Dashboard =====
export interface PoolStatus {
  name: string;
  free: number;
  used_by_autopt: number;
  capacity_cap: number | null;
}

export interface ProfileStatus {
  uploaded: number;
  downloaded: number;
  ratio: number;
  bonus: number;
}

export interface TaskTiming {
  /** unix secs, 0 = unknown / not yet run */
  last: number;
  /** unix secs, 0 = unknown */
  next: number;
  interval_secs: number;
}

export interface Dashboard {
  auto_download: boolean;
  managed_count: number;
  pools: PoolStatus[];
  profile: ProfileStatus;
  reclaim_mode: ReclaimMode;
  uploaded_total: number;
  used_by_autopt: number;
  /** unix secs (server clock) */
  server_now?: number;
  scan?: TaskTiming;
  reclaim?: TaskTiming;
}

// ===== Torrents =====
export interface ManagedView {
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
  hnr_satisfied: boolean;
  protected: boolean;
  site_extra: Record<string, unknown>;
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

export interface RulesPayload {
  admission_rules: RuleSet;
  retention_rules: RuleSet;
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
  matched: boolean;
  reason: string;
}

export interface DryRunResult {
  sample: DryRunSample[];
}

// ===== Config =====
export type ReclaimMode = 'dry_run' | 'live';
export type Objective = 'balanced' | 'max_upload' | 'max_bonus';
export type Eviction = 'preserve_large' | 'fewest_deletions' | 'min_overshoot';
export type ReclaimTiming = 'on_pressure' | 'eager_buffer' | 'replace_on_better';
export type ScopeMode = 'by_tag' | 'by_path' | 'by_tag_and_path' | 'off';

export interface ManagementScope {
  mode: ScopeMode;
  prefixes?: string[];
}

export interface Prefs {
  objective: Objective;
  eviction: Eviction;
  reclaim_timing: ReclaimTiming;
  reclaim_mode: ReclaimMode;
  management_scope: ManagementScope;
  adopt_existing_on_first_attach: boolean;
  reserve_bytes: number;
  buffer_bytes: number;
  capacity_cap: number | null;
  min_seed_secs: number;
  target_ratio: number;
  allow_break_hnr: boolean;
  save_path: string | null;
  category: string | null;
  paused_on_add: boolean;
  auto_download: boolean;
  max_add_per_cycle: number;
  scan_interval_secs: number;
  monitor_interval_secs: number;
  reclaim_interval_secs: number;
  weights_override?: unknown;
  [key: string]: unknown;
}

export interface SiteCfg {
  id: string;
  kind: string;
  base: string | null;
  enabled: boolean;
  has_key: boolean;
}

export interface DownloaderCfg {
  id: string;
  kind: string;
  name: string;
  url: string;
  username: string;
  enabled: boolean;
  has_password: boolean;
}

export interface NetworkScopes {
  telegram: boolean;
  site: boolean;
  downloader: boolean;
  webhook: boolean;
  bark: boolean;
  ntfy: boolean;
  smtp: boolean;
}

export interface NetworkConfig {
  proxy_url: string | null;
  scopes: NetworkScopes;
}

export interface Config {
  sites: SiteCfg[];
  downloaders: DownloaderCfg[];
  prefs: Prefs;
  network: NetworkConfig;
}

// ===== Notifications =====
export type Severity = 'info' | 'warning' | 'error';

export interface NotifyEventVar {
  name: string;
  desc: string;
}

export interface NotifyEventSchema {
  id: string;
  label: string;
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
