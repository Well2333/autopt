<script lang="ts">
  import type { Snippet } from 'svelte';
  interface Props { label: string; hint?: string; children: Snippet; warn?: string | null; }
  let { label, hint, children, warn = null }: Props = $props();
</script>

<label class="flex flex-col gap-1.5">
  <span class="lbl">{label}</span>
  <!-- 控件紧跟单行标签，使同一行多个 Field 的控件始终对齐；说明文字放控件下方，
       其高度差不再影响控件的垂直位置（避免长 hint 把输入框顶下去导致同行错位）。 -->
  {@render children()}
  {#if hint}
    <span class="text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">{hint}</span>
  {/if}
  {#if warn}
    <span class="flex items-start gap-1.5 text-[0.7rem] leading-snug text-[var(--color-warn)]">
      <svg class="mt-0.5 shrink-0" viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d="M12 9v4M12 17h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/></svg>
      {warn}
    </span>
  {/if}
</label>
