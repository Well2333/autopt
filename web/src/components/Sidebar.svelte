<script lang="ts">
  import Logo from './Logo.svelte';
  import NavList from './NavList.svelte';
  import { events, toasts } from '../lib/events.svelte';
  import { api } from '../lib/api';
  import type { Meta } from '../lib/types';
  import Modal from './Modal.svelte';

  interface Props { ontogglelog: () => void; logCount: number; onsetup?: () => void; }
  let { ontogglelog, logCount, onsetup }: Props = $props();

  let meta = $state<Meta | null>(null);
  let confirmOpen = $state(false);
  let applying = $state(false);

  $effect(() => {
    api.meta().then((m) => (meta = m)).catch(() => {});
  });

  async function applyUpdate() {
    if (applying) return;
    applying = true;
    try {
      await api.updateApply();
      confirmOpen = false;
      toasts.info('正在更新并重启，请稍候刷新…');
    } catch {
      toasts.err('触发更新失败');
    } finally {
      applying = false;
    }
  }
</script>

<aside class="flex h-full w-60 shrink-0 flex-col border-r border-[var(--color-line)] bg-[var(--color-surface)]/70 px-4 py-5 backdrop-blur">
  <div class="px-1 pb-6">
    <Logo />
  </div>

  <div class="flex-1">
    <NavList />
  </div>

  <div class="flex flex-col gap-3 pt-4">
    <button class="btn btn-ghost w-full justify-start" onclick={() => onsetup?.()}>
      <span class="flex items-center gap-2">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18h6M10 22h4M12 2a7 7 0 0 0-4 12.7c.6.5 1 1.2 1 2H15c0-.8.4-1.5 1-2A7 7 0 0 0 12 2z"/></svg>
        设置向导
      </span>
    </button>

    <button class="btn btn-ghost w-full justify-between" onclick={ontogglelog}>
      <span class="flex items-center gap-2">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 6h16M4 12h16M4 18h10"/></svg>
        实时日志
      </span>
      {#if logCount > 0}
        <span class="num rounded-full bg-[var(--color-amber-glow)] px-1.5 text-[0.65rem] text-[var(--color-amber)]">{logCount > 99 ? '99+' : logCount}</span>
      {/if}
    </button>

    <div class="flex items-center gap-2 px-1 text-xs text-[var(--color-ink-faint)]">
      <span
        class="h-2 w-2 rounded-full transition-colors"
        style="background:{events.connected ? 'var(--color-teal)' : 'var(--color-ink-faint)'};box-shadow:{events.connected ? '0 0 8px var(--color-teal)' : 'none'};"
      ></span>
      <span class="num">{events.connected ? '事件流已连接' : '事件流离线'}</span>
    </div>

    {#if meta}
      <div class="flex items-center justify-between gap-2 border-t border-[var(--color-line-soft)] px-1 pt-3 text-[0.7rem] text-[var(--color-ink-faint)]">
        <div class="flex items-center gap-1.5">
          <span class="num">v{meta.version}</span>
          {#if meta.update.available}
            <button
              class="num rounded-full bg-[var(--color-amber-glow)] px-1.5 text-[0.6rem] font-semibold text-[var(--color-amber)] transition-colors hover:brightness-110"
              title={meta.update.latest ? `有新版本 v${meta.update.latest}，点击更新` : '有更新可用'}
              onclick={() => (confirmOpen = true)}
            >有更新</button>
          {/if}
        </div>
        {#if meta.github_url}
          <a class="flex items-center gap-1 transition-colors hover:text-[var(--color-ink)]" href={meta.github_url} target="_blank" rel="noopener noreferrer" aria-label="GitHub 仓库">
            <svg viewBox="0 0 24 24" width="14" height="14" fill="currentColor" aria-hidden="true"><path d="M12 2A10 10 0 0 0 8.8 21.5c.5.1.7-.2.7-.5v-1.7c-2.8.6-3.4-1.3-3.4-1.3-.5-1.2-1.1-1.5-1.1-1.5-.9-.6.1-.6.1-.6 1 0 1.5 1 1.5 1 .9 1.5 2.3 1.1 2.9.8 0-.6.3-1.1.6-1.4-2.2-.2-4.6-1.1-4.6-5 0-1.1.4-2 1-2.7 0-.3-.4-1.3.1-2.7 0 0 .8-.3 2.7 1a9.4 9.4 0 0 1 5 0c1.9-1.3 2.7-1 2.7-1 .5 1.4.1 2.4.1 2.7.6.7 1 1.6 1 2.7 0 3.9-2.3 4.8-4.6 5 .4.3.7.9.7 1.9v2.7c0 .3.2.6.7.5A10 10 0 0 0 12 2z"/></svg>
            GitHub
          </a>
        {/if}
      </div>
    {/if}
  </div>
</aside>

<Modal open={confirmOpen} title="更新到新版本？" tone="warn" onclose={() => { if (!applying) confirmOpen = false; }}>
  {#if meta}
    <p>当前版本 <strong class="num text-[var(--color-amber)]">v{meta.version}</strong>{#if meta.update.latest}，可更新到 <strong class="num text-[var(--color-teal)]">v{meta.update.latest}</strong>{/if}。</p>
    <p class="mt-2 text-xs text-[var(--color-ink-faint)]">更新将下载新版本、自我替换并重启服务。重启期间界面会短暂不可用，完成后请手动刷新页面。</p>
  {/if}
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={() => (confirmOpen = false)} disabled={applying}>取消</button>
    <button class="btn btn-primary" onclick={applyUpdate} disabled={applying}>{applying ? '触发中…' : '立即更新'}</button>
  {/snippet}
</Modal>
