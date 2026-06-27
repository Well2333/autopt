import type {
  Dashboard,
  ManagedView,
  RulesSchema,
  DryRunResult,
  Config,
  RuleSet,
  AuditEntry,
  NotifySchema,
  CronPreview,
  ReclaimPreviewItem,
  Recommendation,
  TelemetryProbeResult,
} from './types';

export class ApiError extends Error {
  status: number;
  body: string;
  constructor(status: number, message: string, body = '') {
    super(message);
    this.status = status;
    this.body = body;
  }
}

const BASE = '/api';

async function req<T>(path: string, init?: RequestInit): Promise<T> {
  let res: Response;
  try {
    res = await fetch(BASE + path, {
      headers: { 'Content-Type': 'application/json', ...(init?.headers || {}) },
      ...init,
    });
  } catch {
    throw new ApiError(0, '网络错误，无法连接到后端');
  }
  const text = await res.text();
  if (!res.ok) {
    throw new ApiError(res.status, `请求失败 (${res.status})`, text);
  }
  if (!text) return undefined as T;
  try {
    return JSON.parse(text) as T;
  } catch {
    return text as unknown as T;
  }
}

export const api = {
  // ===== config (THE single config read/write) =====
  config: () => req<Config>('/config'),
  saveConfig: (cfg: Config) =>
    req<void>('/config', { method: 'PUT', body: JSON.stringify(cfg) }),

  // ===== dashboard =====
  dashboard: () => req<Dashboard>('/dashboard'),

  // ===== torrents =====
  torrents: () => req<ManagedView[]>('/torrents'),
  protect: (hash: string) =>
    req<void>(`/torrents/${encodeURIComponent(hash)}/protect`, { method: 'POST' }),
  unprotect: (hash: string) =>
    req<void>(`/torrents/${encodeURIComponent(hash)}/unprotect`, { method: 'POST' }),
  deleteTorrent: (hash: string) =>
    req<void>(`/torrents/${encodeURIComponent(hash)}/delete?confirm=true`, { method: 'POST' }),

  // ===== rules (schema unchanged; dry-run is account-scoped) =====
  rulesSchema: () => req<RulesSchema>('/rules/schema'),
  dryRunRuleSet: (account: string, ruleset: RuleSet) =>
    req<DryRunResult>('/rules/dry-run', {
      method: 'POST',
      body: JSON.stringify({ account, ruleset }),
    }),
  dryRunRhai: (account: string, rhai: string) =>
    req<DryRunResult>('/rules/dry-run', {
      method: 'POST',
      body: JSON.stringify({ account, rhai }),
    }),

  // ===== scan ===== (dry=true → 模拟运行测试：只预览不执行)
  scanRun: (account?: string, dry = false) => {
    const params = new URLSearchParams();
    if (account) params.set('account', account);
    if (dry) params.set('dry_run', '1');
    const qs = params.toString();
    return req<{ ok: boolean; added: number; dry_run: boolean }>(
      qs ? `/scan/run?${qs}` : '/scan/run',
      { method: 'POST' },
    );
  },

  // ===== 推荐：生成刷上行+刷魔力两套规则（带宽自动取各下载器合计）=====
  recommendRules: (account: string, strictness?: number) =>
    req<Recommendation>(
      `/rules/recommend?account=${encodeURIComponent(account)}` +
        (strictness != null ? `&strictness=${strictness}` : ''),
    ),

  // ===== telemetry reachability probe (no data sent) =====
  telemetryProbe: () => req<TelemetryProbeResult>(`/telemetry/probe`),
  // ===== telemetry: send one synthetic test event =====
  telemetryTest: () => req<{ ok: boolean; endpoint?: string; error?: string }>(`/telemetry/test`, { method: 'POST' }),
  // ===== telemetry: pull-eligibility status =====
  telemetryStatus: () => req<{ can_pull: boolean; last_upload_ts: number }>(`/telemetry/status`),

  // ===== cron preview =====
  cronPreview: (expr: string) =>
    req<CronPreview>(`/cron/preview?expr=${encodeURIComponent(expr)}`),

  // ===== adopt (account/downloader scoped) =====
  adopt: (accountId: string, downloaderId: string) =>
    req<{ ok: boolean; adopted: number }>(
      `/accounts/${encodeURIComponent(accountId)}/downloaders/${encodeURIComponent(downloaderId)}/adopt`,
      { method: 'POST' },
    ),

  // ===== reclaim preview =====
  reclaimPreview: (account: string) =>
    req<ReclaimPreviewItem[]>(`/reclaim/preview?account=${encodeURIComponent(account)}`),

  // ===== audit =====
  audit: () => req<AuditEntry[]>('/audit'),

  // ===== notifications =====
  notifySchema: () => req<NotifySchema>('/notifications/schema'),
  testChannel: (channel_id: string) =>
    req<void>('/notifications/test', { method: 'POST', body: JSON.stringify({ channel_id }) }),

  // telegram pairing (auto Chat ID)
  pairStart: () =>
    req<{ session_id: string; code: string; expires_in: number }>(
      '/notifications/telegram/pair/start',
      { method: 'POST' },
    ),
  pairStatus: (sid: string) =>
    req<{ status: string; chat_id: string | null }>(
      `/notifications/telegram/pair/status/${encodeURIComponent(sid)}`,
    ),
  tunnel: () =>
    req<{ active: boolean; url?: string; expires_at?: number }>(
      '/notifications/telegram/tunnel',
    ),
};

export const EVENTS_URL = BASE + '/events';
