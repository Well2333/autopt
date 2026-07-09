<script lang="ts">
  import type { Snippet } from 'svelte';
  interface Props { title: string; subtitle?: string; actions?: Snippet; }
  let { title, subtitle, actions }: Props = $props();
</script>

<div class="mb-5 flex flex-wrap items-end justify-between gap-3">
  <div>
    <h1 class="text-xl font-extrabold tracking-tight md:text-2xl">{title}</h1>
    {#if subtitle}<p class="mt-1 text-sm text-[var(--color-ink-faint)]">{subtitle}</p>{/if}
  </div>
  {#if actions}<div class="flex items-center gap-2">{@render actions()}</div>{/if}
</div>
