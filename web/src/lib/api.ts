import type {
  Dashboard,
  ManagedView,
  RulesPayload,
  RulesSchema,
  DryRunResult,
  Config,
  Prefs,
  RuleSet,
  AuditEntry,
  NotifySchema,
  NotifyConfig,
  NetworkConfig,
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
  } catch (e) {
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
  // dashboard
  dashboard: () => req<Dashboard>('/dashboard'),

  // torrents
  torrents: () => req<ManagedView[]>('/torrents'),
  protect: (hash: string) =>
    req<void>(`/torrents/${encodeURIComponent(hash)}/protect`, { method: 'POST' }),
  unprotect: (hash: string) =>
    req<void>(`/torrents/${encodeURIComponent(hash)}/unprotect`, { method: 'POST' }),
  deleteTorrent: (hash: string) =>
    req<void>(`/torrents/${encodeURIComponent(hash)}/delete?confirm=true`, { method: 'POST' }),

  // rules
  rules: () => req<RulesPayload>('/rules'),
  rulesSchema: () => req<RulesSchema>('/rules/schema'),
  saveRules: (payload: RulesPayload) =>
    req<void>('/rules', { method: 'PUT', body: JSON.stringify(payload) }),
  dryRunRhai: (rhai: string) =>
    req<DryRunResult>('/rules/dry-run', { method: 'POST', body: JSON.stringify({ rhai }) }),
  dryRunRuleSet: (ruleset: RuleSet) =>
    req<DryRunResult>('/rules/dry-run', { method: 'POST', body: JSON.stringify({ ruleset }) }),

  // config
  config: () => req<Config>('/config'),
  savePrefs: (prefs: Prefs) =>
    req<void>('/prefs', { method: 'PUT', body: JSON.stringify(prefs) }),
  saveSite: (site: {
    id: string;
    kind: string;
    api_key?: string;
    base?: string | null;
    enabled: boolean;
  }) => req<void>('/sites', { method: 'POST', body: JSON.stringify(site) }),
  saveDownloader: (dl: {
    id: string;
    kind: string;
    name: string;
    url: string;
    username: string;
    password?: string;
    enabled: boolean;
  }) => req<void>('/downloaders', { method: 'POST', body: JSON.stringify(dl) }),
  adopt: (id: string) =>
    req<void>(`/downloaders/${encodeURIComponent(id)}/adopt`, { method: 'POST' }),

  // scan / run-now
  scanRun: () => req<{ ok: boolean; added: number }>('/scan/run', { method: 'POST' }),

  // audit
  audit: () => req<AuditEntry[]>('/audit'),

  // notifications
  notifySchema: () => req<NotifySchema>('/notifications/schema'),
  notifications: () => req<NotifyConfig>('/notifications'),
  saveNotifications: (cfg: NotifyConfig) =>
    req<void>('/notifications', { method: 'PUT', body: JSON.stringify(cfg) }),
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

  // network / proxy
  saveNetwork: (net: NetworkConfig) =>
    req<void>('/network', { method: 'PUT', body: JSON.stringify(net) }),
};

export const EVENTS_URL = BASE + '/events';
