<script lang="ts">
  import type { Snippet } from 'svelte';
  interface Props { label: string; hint?: string; children: Snippet; warn?: string | null; }
  let { label, hint, children, warn = null }: Props = $props();
</script>

<label class="flex flex-col gap-1.5">
  <span class="lbl">{label}</span>
  <!-- the setting's own description goes directly under the label, above the
       control (and above any per-option descriptions rendered inside children) -->
  {#if hint}
    <span class="-mt-0.5 text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">{hint}</span>
  {/if}
  {@render children()}
  {#if warn}
    <span class="flex items-start gap-1.5 text-[0.7rem] leading-snug text-[var(--color-warn)]">
      <svg class="mt-0.5 shrink-0" viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d="M12 9v4M12 17h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/></svg>
      {warn}
    </span>
  {/if}
</label>
