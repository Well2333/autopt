// Friendly schedule ⇄ 6-field cron (sec min hour dom month dow) helpers.
// autopt uses 6-field cron with leading seconds.

export type CronKind = 'every_n_min' | 'every_n_hour' | 'daily' | 'hourly_at' | 'custom';

export interface CronPreset {
  kind: CronKind;
  /** every_n_min / every_n_hour */
  n: number;
  /** daily: hour 0-23 */
  hour: number;
  /** daily: minute 0-59 / hourly_at: minute 0-59 */
  minute: number;
  /** custom raw expression */
  raw: string;
}

function clampInt(v: number, lo: number, hi: number, dflt: number): number {
  if (!Number.isFinite(v)) return dflt;
  return Math.min(hi, Math.max(lo, Math.round(v)));
}

/** Build a 6-field cron string from a friendly preset. */
export function presetToCron(p: CronPreset): string {
  switch (p.kind) {
    case 'every_n_min': {
      const n = clampInt(p.n, 1, 59, 15);
      return `0 */${n} * * * *`;
    }
    case 'every_n_hour': {
      const n = clampInt(p.n, 1, 23, 1);
      return `0 0 */${n} * * *`;
    }
    case 'daily': {
      const h = clampInt(p.hour, 0, 23, 4);
      const m = clampInt(p.minute, 0, 59, 0);
      return `0 ${m} ${h} * * *`;
    }
    case 'hourly_at': {
      const m = clampInt(p.minute, 0, 59, 0);
      return `0 ${m} * * * *`;
    }
    case 'custom':
    default:
      return p.raw.trim();
  }
}

/** Best-effort parse of a 6-field cron back into a friendly preset. Falls back to custom. */
export function cronToPreset(expr: string | null): CronPreset {
  const base: CronPreset = { kind: 'custom', n: 15, hour: 4, minute: 0, raw: expr ?? '' };
  if (!expr) return base;
  const parts = expr.trim().split(/\s+/);
  if (parts.length !== 6) return base;
  const [sec, min, hour, dom, mon, dow] = parts;
  const allWild = dom === '*' && mon === '*' && dow === '*';

  // every N minutes: 0 */N * * * *
  let mm = /^\*\/(\d+)$/.exec(min);
  if (sec === '0' && mm && hour === '*' && allWild) {
    return { ...base, kind: 'every_n_min', n: Number(mm[1]) };
  }
  // every N hours: 0 0 */N * * *
  let hm = /^\*\/(\d+)$/.exec(hour);
  if (sec === '0' && min === '0' && hm && allWild) {
    return { ...base, kind: 'every_n_hour', n: Number(hm[1]) };
  }
  // daily at HH:MM: 0 M H * * *
  if (sec === '0' && /^\d+$/.test(min) && /^\d+$/.test(hour) && allWild) {
    return { ...base, kind: 'daily', hour: Number(hour), minute: Number(min) };
  }
  // hourly at minute M: 0 M * * * *
  if (sec === '0' && /^\d+$/.test(min) && hour === '*' && allWild) {
    return { ...base, kind: 'hourly_at', minute: Number(min) };
  }
  return base;
}

/** Human description of a cron preset, e.g. "每 15 分钟". */
export function describeCron(expr: string | null): string {
  if (!expr) return '继承站点类型默认';
  const p = cronToPreset(expr);
  switch (p.kind) {
    case 'every_n_min':
      return `每 ${p.n} 分钟`;
    case 'every_n_hour':
      return `每 ${p.n} 小时`;
    case 'daily':
      return `每天 ${String(p.hour).padStart(2, '0')}:${String(p.minute).padStart(2, '0')}`;
    case 'hourly_at':
      return `每小时第 ${p.minute} 分`;
    default:
      return expr;
  }
}
