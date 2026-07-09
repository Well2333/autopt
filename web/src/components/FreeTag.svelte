<script lang="ts">
  import { fmtDurationShort } from '../lib/format';

  interface Props {
    is_free?: boolean;
    /** snake_case discount: normal | free | free2x | percent50 | percent70 */
    discount?: string;
    free_remaining_secs?: number;
  }
  let { is_free = false, discount = '', free_remaining_secs = 0 }: Props = $props();

  // free 倍数标签
  const label = $derived.by(() => {
    if (discount === 'free2x') return '2×FREE';
    if (discount === 'free' || is_free) return 'FREE';
    if (discount === 'percent50') return '50%';
    if (discount === 'percent70') return '30%';
    return '';
  });
  const isFreeKind = $derived(discount === 'free' || discount === 'free2x' || (is_free && discount !== 'percent50' && discount !== 'percent70'));
</script>

{#if label}
  <span class="inline-flex items-center gap-1">
    <span
      class="rounded px-1 py-0.5 text-[0.6rem] font-bold leading-none"
      style="color:{isFreeKind ? 'var(--color-teal)' : 'var(--color-warn)'};background:{isFreeKind ? 'rgba(52,211,181,0.12)' : 'rgba(231,185,74,0.12)'};"
    >{label}</span>
    {#if isFreeKind && free_remaining_secs > 0}
      <span class="text-[0.62rem] text-[var(--color-ink-faint)]">剩 {fmtDurationShort(free_remaining_secs)}</span>
    {/if}
  </span>
{/if}
