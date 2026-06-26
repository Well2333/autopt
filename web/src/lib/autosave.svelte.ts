import { ApiError } from './api';
import { toasts } from './events.svelte';

export type SaveState = 'idle' | 'saving' | 'saved' | 'error';

/**
 * Debounced auto-saver. Call `schedule(snapshot)` whenever the form changes;
 * after `delay` ms of quiet it invokes `save(snapshot)`. Exposes a reactive
 * `status` for a subtle indicator. Errors surface as a toast.
 */
export class AutoSaver<T> {
  status = $state<SaveState>('idle');
  private timer: ReturnType<typeof setTimeout> | null = null;
  private savedTimer: ReturnType<typeof setTimeout> | null = null;
  private inFlight = 0;

  constructor(
    private save: (snap: T) => Promise<void>,
    private delay = 700,
  ) {}

  schedule(snap: T) {
    if (this.timer) clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.run(snap);
    }, this.delay);
  }

  /** Save immediately (e.g. on unmount or confirm flows). */
  flushNow(snap: T) {
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    void this.run(snap);
  }

  private async run(snap: T) {
    const token = ++this.inFlight;
    this.status = 'saving';
    try {
      await this.save(snap);
      if (token !== this.inFlight) return; // a newer save superseded us
      this.status = 'saved';
      if (this.savedTimer) clearTimeout(this.savedTimer);
      this.savedTimer = setTimeout(() => {
        if (this.status === 'saved') this.status = 'idle';
      }, 1800);
    } catch (e) {
      if (token !== this.inFlight) return;
      this.status = 'error';
      toasts.err(e instanceof ApiError ? e.body || e.message : '保存失败');
    }
  }

  dispose() {
    if (this.timer) clearTimeout(this.timer);
    if (this.savedTimer) clearTimeout(this.savedTimer);
  }
}
