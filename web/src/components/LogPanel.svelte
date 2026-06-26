<script lang="ts">
  import { events } from '../lib/events.svelte';
  import { logTone } from '../lib/states';
  import { fmtTime, fmtDateTime } from '../lib/format';
  import { api } from '../lib/api';
  import type { AuditEntry } from '../lib/types';

  interface Props { open: boolean; onclose: () => void; }
  let { open, onclose }: Props = $props();

  let tab = $state<'live' | 'audit'>('live');
  let audit = $state<AuditEntry[]>([]);
  let auditLoading = $state(false);
  let auditLoaded = false;
  let autoscroll = $state(true);
  let body = $state<HTMLDivElement | null>(null);

  const toneColor: Record<string, string> = {
    danger: 'var(--color-danger)',
    warn: 'var(--color-warn)',
    info: 'var(--color-info)',
    mute: 'var(--color-ink-faint)',
  };

  async function loadAudit() {
    if (auditLoaded) return;
    auditLoading = true;
    try {
      audit = await api.audit();
      auditLoaded = true;
    } catch {
      audit = [];
    } finally {
      auditLoading = false;
    }
  }

  $effect(() => {
    if (tab === 'audit' && open) loadAudit();
  });

  // autoscroll on new logs
  $effect(() => {
    void events.logs.length;
    if (autoscroll && body && tab === 'live') {
      queueMicrotask(() => { if (body) body.scrollTop = body.scrollHeight; });
    }
  });
</script>

{#if open}
  <div class="fixed inset-0 z-[90]">
    <button class="absolute inset-0 bg-black/50 backdrop-blur-[2px]" aria-label="关闭日志" onclick={onclose}></button>
    <aside
      class="absolute right-0 top-0 flex h-full w-full max-w-md flex-col border-l border-[var(--color-line)] bg-[var(--color-surface)] shadow-2xl"
      style="animation:slideIn 0.24s cubic-bezier(0.16,1,0.3,1) both;"
    >
      <header class="flex items-center justify-between border-b border-[var(--color-line)] px-4 py-3">
        <div class="flex items-center gap-2.5">
          <span class="h-2 w-2 rounded-full" style="background:{events.connected ? 'var(--color-teal)' : 'var(--color-ink-faint)'};box-shadow:{events.connected ? '0 0 8px var(--color-teal)' : 'none'};"></span>
          <h3 class="text-sm font-bold">实时监控</h3>
        </div>
        <button class="btn btn-ghost btn-xs" onclick={onclose} aria-label="关闭">✕</button>
      </header>

      <div class="flex items-center gap-1 border-b border-[var(--color-line)] px-3 py-2">
        <button class="btn btn-xs {tab === 'live' ? 'btn-primary' : 'btn-ghost'}" onclick={() => (tab = 'live')}>实时日志</button>
        <button class="btn btn-xs {tab === 'audit' ? 'btn-primary' : 'btn-ghost'}" onclick={() => (tab = 'audit')}>操作历史</button>
        <div class="flex-1"></div>
        {#if tab === 'live'}
          <label class="flex cursor-pointer items-center gap-1.5 text-xs text-[var(--color-ink-faint)]">
            <input type="checkbox" bind:checked={autoscroll} class="accent-[var(--color-amber)]" />
            跟随
          </label>
          <button class="btn btn-ghost btn-xs" onclick={() => events.clear()}>清空</button>
        {/if}
      </div>

      <div bind:this={body} class="num flex-1 overflow-y-auto px-3 py-2 text-xs leading-relaxed">
        {#if tab === 'live'}
          {#if events.logs.length === 0}
            <div class="flex h-full flex-col items-center justify-center gap-2 text-center text-[var(--color-ink-faint)]">
              <svg viewBox="0 0 24 24" width="34" height="34" fill="none" stroke="currentColor" stroke-width="1.4"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>
              <p>等待事件流…</p>
              <p class="text-[0.65rem]">后端产生活动时日志会自动出现</p>
            </div>
          {:else}
            {#each events.logs as log, i (i)}
              {@const tone = logTone(log.level)}
              <div class="flex gap-2 border-b border-[var(--color-line-soft)] py-1 last:border-0">
                <span class="shrink-0 text-[var(--color-ink-faint)]">{fmtTime(log.ts)}</span>
                <span class="shrink-0 font-bold uppercase" style="color:{toneColor[tone]};">{log.level.slice(0, 4)}</span>
                <span class="break-words text-[var(--color-ink-dim)]">{log.msg}</span>
              </div>
            {/each}
          {/if}
        {:else}
          {#if auditLoading}
            <div class="space-y-2 py-2">
              {#each Array(6) as _, i (i)}<div class="skel h-8"></div>{/each}
            </div>
          {:else if audit.length === 0}
            <div class="flex h-full items-center justify-center text-[var(--color-ink-faint)]">暂无操作历史</div>
          {:else}
            {#each audit as a, i (i)}
              <div class="flex flex-col gap-0.5 border-b border-[var(--color-line-soft)] py-2 last:border-0">
                <div class="flex items-center justify-between">
                  <span class="badge b-violet">{a.kind}</span>
                  <span class="text-[var(--color-ink-faint)]">{fmtDateTime(a.ts)}</span>
                </div>
                <span class="text-[var(--color-ink-dim)]">{a.detail}</span>
              </div>
            {/each}
          {/if}
        {/if}
      </div>
    </aside>
  </div>
{/if}

<style>
  @keyframes slideIn { from { transform: translateX(100%); } to { transform: none; } }
</style>
