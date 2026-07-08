import { eventsUrl } from './api';
import { auth } from './auth.svelte';
import type { LogEvent } from './types';

const MAX = 500;

class EventStore {
  logs = $state<LogEvent[]>([]);
  connected = $state(false);
  private es: EventSource | null = null;
  private retry: ReturnType<typeof setTimeout> | null = null;

  connect() {
    if (this.es) return;
    if (!auth.token) return; // 无令牌先不连，待登录后由 App 触发
    this.open();
  }

  private open() {
    try {
      this.es = new EventSource(eventsUrl());
    } catch {
      this.scheduleReconnect();
      return;
    }
    this.es.onopen = () => {
      this.connected = true;
    };
    this.es.onmessage = (ev) => this.ingest(ev.data);
    // named events fallback
    ['log', 'event', 'message'].forEach((name) => {
      this.es?.addEventListener(name, (ev) => this.ingest((ev as MessageEvent).data));
    });
    this.es.onerror = () => {
      this.connected = false;
      this.es?.close();
      this.es = null;
      this.scheduleReconnect();
    };
  }

  private scheduleReconnect() {
    if (this.retry) return;
    this.retry = setTimeout(() => {
      this.retry = null;
      this.open();
    }, 3000);
  }

  private ingest(raw: string) {
    if (!raw) return;
    let evt: LogEvent;
    try {
      const obj = JSON.parse(raw);
      evt = {
        ts: typeof obj.ts === 'number' ? obj.ts : Math.floor(Date.now() / 1000),
        level: obj.level || 'info',
        msg: obj.msg ?? obj.message ?? raw,
      };
    } catch {
      evt = { ts: Math.floor(Date.now() / 1000), level: 'info', msg: raw };
    }
    this.logs.push(evt);
    if (this.logs.length > MAX) this.logs.splice(0, this.logs.length - MAX);
  }

  clear() {
    this.logs = [];
  }
}

export const events = new EventStore();

// ---- toasts ----
export interface Toast {
  id: number;
  kind: 'ok' | 'err' | 'info';
  msg: string;
}

class ToastStore {
  items = $state<Toast[]>([]);
  private seq = 1;

  push(kind: Toast['kind'], msg: string) {
    const id = this.seq++;
    this.items.push({ id, kind, msg });
    setTimeout(() => this.dismiss(id), 4200);
  }
  ok(msg: string) { this.push('ok', msg); }
  err(msg: string) { this.push('err', msg); }
  info(msg: string) { this.push('info', msg); }

  dismiss(id: number) {
    this.items = this.items.filter((t) => t.id !== id);
  }
}

export const toasts = new ToastStore();
