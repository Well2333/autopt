<script lang="ts">
  // Subtle auto-save status indicator. Place where a 保存 button used to be.
  interface Props { status: 'idle' | 'saving' | 'saved' | 'error'; }
  let { status }: Props = $props();
</script>

{#if status === 'saving'}
  <span class="inline-flex items-center gap-1.5 text-xs text-[var(--color-ink-faint)]">
    <svg class="animate-spin" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-6.2-8.5"/></svg>
    保存中…
  </span>
{:else if status === 'saved'}
  <span class="inline-flex items-center gap-1.5 text-xs text-[var(--color-teal)]">
    <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>
    已保存
  </span>
{:else if status === 'error'}
  <span class="inline-flex items-center gap-1.5 text-xs text-[var(--color-danger)]">
    <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M12 8v4m0 4h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/></svg>
    保存失败
  </span>
{/if}
