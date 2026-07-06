import type { Config } from './types';
import { api, ApiError } from './api';
import { AutoSaver } from './autosave.svelte';
import { toasts } from './events.svelte';

/**
 * Single shared, reactive config store. v2 has ONE config write endpoint
 * (PUT /api/config) for everything (global / site_types / accounts / downloaders /
 * rules). Pages mutate `store.cfg` then call `store.touch()` for debounced
 * auto-save, or `store.saveNow()` for immediate persistence (structural /
 * credential changes). Secrets are sent as plaintext only when freshly entered;
 * redacted `has_*` markers are stripped before sending.
 */

/** Strip redacted markers; secrets remain only as plaintext when present. */
function sanitize(cfg: Config): Config {
  const out = structuredClone(cfg) as Config;

  // accounts + nested downloaders
  for (const acc of out.accounts) {
    if (acc.api_key === '' || acc.api_key == null) delete acc.api_key;
    delete acc.has_api_key;
    for (const dl of acc.downloaders) {
      if (dl.password === '' || dl.password == null) delete dl.password;
      delete dl.has_password;
    }
  }

  // global tunnel
  const t = out.global.tunnel;
  if (t.named_token === '' || t.named_token == null) delete t.named_token;
  delete t.has_named_token;

  // notification channel secrets (has_<secret> markers)
  for (const ch of out.global.notifications.channels) {
    for (const k of Object.keys(ch.settings)) {
      if (k.startsWith('has_')) delete ch.settings[k];
    }
  }

  return out;
}

class ConfigStore {
  cfg = $state<Config | null>(null);
  loading = $state(true);
  error = $state<string | null>(null);

  private baseline = '';
  private saver = new AutoSaver<Config>((snap) => this.persist(snap));
  private loadPromise: Promise<void> | null = null;

  /** snapshot signature for change detection */
  private sig(c: Config): string {
    return JSON.stringify(sanitize(c));
  }

  /**
   * Load the config exactly once. Concurrent callers share the in-flight
   * request; once loaded successfully it returns immediately. A previous
   * failed attempt is retried. Use this for app bootstrap so the wizard and
   * first-run check work no matter which page is shown first.
   */
  ensureLoaded(): Promise<void> {
    if (this.cfg) return Promise.resolve();
    if (this.loadPromise) return this.loadPromise;
    this.loadPromise = this.load().finally(() => {
      this.loadPromise = null;
    });
    return this.loadPromise;
  }

  async load(): Promise<void> {
    this.loading = true;
    try {
      const c = await api.config();
      this.cfg = c;
      this.baseline = this.sig(c);
      this.error = null;
    } catch (e) {
      this.error = e instanceof Error ? e.message : '加载失败';
    } finally {
      this.loading = false;
    }
  }

  get status() {
    return this.saver.status;
  }

  private async persist(snap: Config): Promise<void> {
    const out = sanitize(snap);
    await api.saveConfig(out);
    this.baseline = JSON.stringify(out);
  }

  /** schedule a debounced save if anything changed */
  touch(): void {
    if (!this.cfg) return;
    const snap = structuredClone($state.snapshot(this.cfg)) as Config;
    if (this.sig(snap) === this.baseline) return;
    this.saver.schedule(snap);
  }

  /** flush any pending debounced save immediately (e.g. on page unmount) */
  flush(): void {
    if (!this.cfg) return;
    const snap = structuredClone($state.snapshot(this.cfg)) as Config;
    if (this.sig(snap) === this.baseline) return;
    this.saver.flushNow(snap);
  }

  /** persist immediately; returns true on success (toasts on error) */
  async saveNow(): Promise<boolean> {
    if (!this.cfg) return false;
    const snap = structuredClone($state.snapshot(this.cfg)) as Config;
    try {
      await this.persist(snap);
      return true;
    } catch (e) {
      toasts.err(e instanceof ApiError ? e.body || e.message : '保存失败');
      return false;
    }
  }

  dispose(): void {
    this.saver.dispose();
  }
}

export const configStore = new ConfigStore();
