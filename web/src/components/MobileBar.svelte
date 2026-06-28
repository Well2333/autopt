<script lang="ts">
  import Logo from './Logo.svelte';
  import NavList from './NavList.svelte';
  import { events } from '../lib/events.svelte';
  import { NAV } from '../lib/nav';
  import { router } from '../lib/router.svelte';

  interface Props { ontogglelog: () => void; logCount: number; onsetup?: () => void; }
  let { ontogglelog, logCount, onsetup }: Props = $props();

  let drawerOpen = $state(false);
  const title = $derived(NAV.find((n) => n.id === router.current)?.label ?? 'autopt');
</script>

<header
  class="sticky top-0 z-40 flex items-center justify-between gap-2 border-b border-[var(--color-line)] bg-[var(--color-surface)]/85 px-3 py-2.5 backdrop-blur-md"
  style="padding-top: max(0.625rem, env(safe-area-inset-top));"
>
  <button class="btn btn-ghost btn-xs !p-2" aria-label="打开菜单" onclick={() => (drawerOpen = true)}>
    <svg viewBox="0 0 24 24" width="20" height="20" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 6h16M4 12h16M4 18h16"/></svg>
  </button>
  <span class="text-sm font-bold tracking-tight">{title}</span>
  <button class="btn btn-ghost btn-xs !p-2 relative" aria-label="实时日志" onclick={ontogglelog}>
    <svg viewBox="0 0 24 24" width="18" height="18" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 6h16M4 12h16M4 18h10"/></svg>
    {#if logCount > 0}
      <span class="absolute -right-1 -top-1 h-2.5 w-2.5 rounded-full" style="background:var(--color-amber);"></span>
    {/if}
  </button>
</header>

{#if drawerOpen}
  <div class="fixed inset-0 z-50 md:hidden">
    <button class="absolute inset-0 bg-black/60 backdrop-blur-sm" aria-label="关闭菜单" onclick={() => (drawerOpen = false)}></button>
    <aside class="slide-x absolute left-0 top-0 flex h-full w-[78%] max-w-72 flex-col border-r border-[var(--color-line)] bg-[var(--color-surface)] px-4 py-5 shadow-2xl">
      <div class="flex items-center justify-between px-1 pb-6">
        <Logo />
        <button class="btn btn-ghost btn-xs" aria-label="关闭" onclick={() => (drawerOpen = false)}>✕</button>
      </div>
      <div class="flex-1">
        <NavList onnavigate={() => (drawerOpen = false)} />
      </div>
      <button class="btn btn-ghost w-full justify-start" onclick={() => { drawerOpen = false; onsetup?.(); }}>
        <span class="flex items-center gap-2">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18h6M10 22h4M12 2a7 7 0 0 0-4 12.7c.6.5 1 1.2 1 2H15c0-.8.4-1.5 1-2A7 7 0 0 0 12 2z"/></svg>
          设置向导
        </span>
      </button>
      <div class="flex items-center gap-2 px-1 pt-4 text-xs text-[var(--color-ink-faint)]">
        <span class="h-2 w-2 rounded-full" style="background:{events.connected ? 'var(--color-teal)' : 'var(--color-ink-faint)'};"></span>
        <span class="num">{events.connected ? '事件流已连接' : '事件流离线'}</span>
      </div>
    </aside>
  </div>
{/if}
