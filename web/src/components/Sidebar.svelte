<script lang="ts">
  import Logo from './Logo.svelte';
  import NavList from './NavList.svelte';
  import { events } from '../lib/events.svelte';

  interface Props { ontogglelog: () => void; logCount: number; }
  let { ontogglelog, logCount }: Props = $props();
</script>

<aside class="flex h-full w-60 shrink-0 flex-col border-r border-[var(--color-line)] bg-[var(--color-surface)]/70 px-4 py-5 backdrop-blur">
  <div class="px-1 pb-6">
    <Logo />
  </div>

  <div class="flex-1">
    <NavList />
  </div>

  <div class="flex flex-col gap-3 pt-4">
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
  </div>
</aside>
