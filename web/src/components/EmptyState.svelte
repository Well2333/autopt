<script lang="ts">
  import type { Snippet } from 'svelte';
  interface Props { icon?: string; title: string; hint?: string; children?: Snippet; }
  let {
    icon = 'M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18zm0 5v5m0 3h.01',
    title,
    hint,
    children,
  }: Props = $props();
</script>

<div class="panel-flat flex flex-col items-center justify-center gap-3 px-6 py-16 text-center">
  <div class="grid h-14 w-14 place-items-center rounded-full" style="background:var(--color-panel-2);border:1px solid var(--color-line);">
    <svg viewBox="0 0 24 24" width="26" height="26" fill="none" stroke="var(--color-ink-faint)" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><path d={icon}/></svg>
  </div>
  <h3 class="text-base font-bold">{title}</h3>
  {#if hint}<p class="max-w-sm text-sm text-[var(--color-ink-faint)]">{hint}</p>{/if}
  {#if children}<div class="mt-1">{@render children()}</div>{/if}
</div>
