<script lang="ts">
  import { NAV } from '../lib/nav';
  import { router } from '../lib/router.svelte';
  import type { Route } from '../lib/router.svelte';

  interface Props { onnavigate?: () => void; }
  let { onnavigate }: Props = $props();

  function go(id: Route) {
    router.go(id);
    onnavigate?.();
  }
</script>

<nav class="flex flex-col gap-1" aria-label="主导航">
  {#each NAV as item (item.id)}
    {@const active = router.current === item.id}
    <button
      class="group relative flex items-center gap-3 rounded-lg px-3 py-2.5 text-sm font-semibold transition-colors"
      style={active
        ? 'background:var(--color-amber-glow);color:var(--color-amber);'
        : 'color:var(--color-ink-dim);'}
      onmouseover={(e) => { if (!active) (e.currentTarget as HTMLElement).style.color = 'var(--color-ink)'; }}
      onmouseout={(e) => { if (!active) (e.currentTarget as HTMLElement).style.color = 'var(--color-ink-dim)'; }}
      onfocus={(e) => { if (!active) (e.currentTarget as HTMLElement).style.color = 'var(--color-ink)'; }}
      onblur={(e) => { if (!active) (e.currentTarget as HTMLElement).style.color = 'var(--color-ink-dim)'; }}
      aria-current={active ? 'page' : undefined}
      onclick={() => go(item.id)}
    >
      {#if active}
        <span class="absolute -left-2.5 top-1/2 h-5 w-1 -translate-y-1/2 rounded-full" style="background:var(--color-amber);box-shadow:0 0 10px var(--color-amber);"></span>
      {/if}
      <svg viewBox="0 0 24 24" width="18" height="18" fill="currentColor" aria-hidden="true">
        <path d={item.icon} />
      </svg>
      <span>{item.label}</span>
    </button>
  {/each}
</nav>
