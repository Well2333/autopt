// Centralized formatting: bytes, durations, ratios, numbers.

const KIB = 1024;

/** Bytes -> human binary units (KiB/MiB/GiB/TiB). */
export function fmtBytes(bytes: number | null | undefined, digits = 2): string {
  if (bytes == null || isNaN(bytes)) return '—';
  if (bytes === 0) return '0 B';
  const neg = bytes < 0;
  let b = Math.abs(bytes);
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB'];
  let i = 0;
  while (b >= KIB && i < units.length - 1) {
    b /= KIB;
    i++;
  }
  const d = i === 0 ? 0 : digits;
  return `${neg ? '-' : ''}${b.toFixed(d).replace(/\.?0+$/, (m) => (m.includes('.') ? '' : m))} ${units[i]}`;
}

/** Bytes/s -> human rate. */
export function fmtRate(bps: number | null | undefined): string {
  if (!bps || bps <= 0) return '—';
  return `${fmtBytes(bps, 1)}/s`;
}

/** GiB float -> "X.XX GiB" (already in GiB). */
export function fmtGiB(gib: number | null | undefined, digits = 2): string {
  if (gib == null || isNaN(gib)) return '—';
  return `${gib.toFixed(digits)} GiB`;
}

/** Seconds -> human "Xd Yh Zm". */
export function fmtDuration(secs: number | null | undefined): string {
  if (secs == null || isNaN(secs) || secs <= 0) return '—';
  const s = Math.floor(secs);
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  const parts: string[] = [];
  if (d) parts.push(`${d}天`);
  if (h) parts.push(`${h}时`);
  if (m && !d) parts.push(`${m}分`);
  if (!parts.length) return `${s}秒`;
  return parts.slice(0, 2).join(' ');
}

/** Ratio -> formatted, with ∞ for divide-by-zero-ish. */
export function fmtRatio(r: number | null | undefined): string {
  if (r == null || isNaN(r)) return '—';
  if (!isFinite(r)) return '∞';
  return r.toFixed(2);
}

export function fmtNum(n: number | null | undefined, digits = 0): string {
  if (n == null || isNaN(n)) return '—';
  return n.toLocaleString('zh-CN', { maximumFractionDigits: digits });
}

/** Unix seconds -> local HH:MM:SS. */
export function fmtTime(ts: number): string {
  return new Date(ts * 1000).toLocaleTimeString('zh-CN', { hour12: false });
}

/** Unix seconds -> local date+time. */
export function fmtDateTime(ts: number): string {
  return new Date(ts * 1000).toLocaleString('zh-CN', { hour12: false });
}

/** Bytes -> GiB number for editing inputs. */
export function bytesToGiB(bytes: number | null | undefined): number | null {
  if (bytes == null) return null;
  return bytes / (KIB * KIB * KIB);
}

/** GiB number -> bytes (rounded). */
export function giBToBytes(gib: number | null | undefined): number | null {
  if (gib == null || isNaN(gib as number)) return null;
  return Math.round((gib as number) * KIB * KIB * KIB);
}

/** Pick a sensible binary unit + value for a capacity input (auto GiB/TiB). */
export function bytesToBigUnit(bytes: number | null): { value: number | null; unit: 'GiB' | 'TiB' } {
  if (bytes == null) return { value: null, unit: 'GiB' };
  const gib = bytes / (KIB * KIB * KIB);
  if (gib >= 1024) return { value: +(gib / 1024).toFixed(3), unit: 'TiB' };
  return { value: +gib.toFixed(2), unit: 'GiB' };
}

export function bigUnitToBytes(value: number | null, unit: 'GiB' | 'TiB'): number | null {
  if (value == null || isNaN(value)) return null;
  const mult = unit === 'TiB' ? KIB ** 4 : KIB ** 3;
  return Math.round(value * mult);
}

/** Short human duration, e.g. "15 分钟"、"2 小时"、"1 天 3 小时"、"30 秒". */
export function fmtDurationShort(secs: number | null | undefined): string {
  if (secs == null || isNaN(secs) || secs <= 0) return '—';
  const s = Math.floor(secs);
  if (s < 60) return `${s} 秒`;
  const d = Math.floor(s / 86400);
  const h = Math.floor((s % 86400) / 3600);
  const m = Math.floor((s % 3600) / 60);
  const parts: string[] = [];
  if (d) parts.push(`${d} 天`);
  if (h) parts.push(`${h} 小时`);
  if (m && !d) parts.push(`${m} 分钟`);
  return parts.slice(0, 2).join(' ') || `${s} 秒`;
}

/** Future relative time from a remaining-seconds delta, e.g. "约 8 分钟后". ≤0 -> "即将运行". */
export function fmtRelFuture(deltaSecs: number | null | undefined): string {
  if (deltaSecs == null || isNaN(deltaSecs)) return '—';
  if (deltaSecs <= 0) return '即将运行';
  return `约 ${fmtDurationShort(deltaSecs)}后`;
}

/** Past relative time from an elapsed-seconds delta, e.g. "5 分钟前". <=0 -> "刚刚". */
export function fmtRelPast(deltaSecs: number | null | undefined): string {
  if (deltaSecs == null || isNaN(deltaSecs)) return '—';
  if (deltaSecs <= 0) return '刚刚';
  return `${fmtDurationShort(deltaSecs)}前`;
}

export function clsx(...parts: (string | false | null | undefined)[]): string {
  return parts.filter(Boolean).join(' ');
}
