<script lang="ts">
  import type { PoolStatus } from '../lib/types';
  import { fmtBytes } from '../lib/format';

  interface Props { pool: PoolStatus; delay?: number; }
  let { pool, delay = 0 }: Props = $props();

  // Total reference = free + used_by_autopt (what's observable). capacity_cap is the
  // self-imposed ceiling autopt won't exceed.
  const total = $derived(Math.max(pool.free + pool.used_by_autopt, 1));
  const usedPct = $derived((pool.used_by_autopt / total) * 100);
  const freePct = $derived((pool.free / total) * 100);
  // cap marker position relative to total (may exceed 100% -> clamp)
  const capPct = $derived(
    pool.capacity_cap != null ? Math.min((pool.capacity_cap / total) * 100, 100) : null
  );
  const capUsedPct = $derived(
    pool.capacity_cap != null && pool.capacity_cap > 0
      ? (pool.used_by_autopt / pool.capacity_cap) * 100
      : null
  );
</script>

<div class="panel fade-up p-5" style="animation-delay:{delay}ms;">
  <div class="flex items-center justify-between">
    <div class="flex items-center gap-2">
      <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-amber)" stroke-width="2" stroke-linecap="round"><ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/></svg>
      <h3 class="text-sm font-bold">下载器 · <span class="num">{pool.name}</span></h3>
    </div>
    {#if capUsedPct != null}
      <span class="num text-xs text-[var(--color-ink-faint)]">占用上限 {capUsedPct.toFixed(1)}%</span>
    {/if}
  </div>

  <!-- stacked bar -->
  <div class="relative mt-4 h-5 w-full overflow-hidden rounded-md bg-[var(--color-void)] ring-1 ring-inset ring-[var(--color-line)]">
    <div class="absolute inset-y-0 left-0 transition-[width] duration-700" style="width:{usedPct}%;background:linear-gradient(90deg,var(--color-amber),var(--color-amber-soft));"></div>
    <div class="absolute inset-y-0 transition-[width,left] duration-700" style="left:{usedPct}%;width:{freePct}%;background:repeating-linear-gradient(135deg, var(--color-line-soft) 0 6px, var(--color-panel) 6px 12px);"></div>
    {#if capPct != null && capPct < 100}
      <div class="absolute inset-y-0 w-0.5" style="left:{capPct}%;background:var(--color-teal);box-shadow:0 0 6px var(--color-teal);" title="autopt 容量上限"></div>
    {/if}
  </div>

  <div class="mt-3 grid grid-cols-2 gap-3 text-xs sm:grid-cols-3">
    <div class="flex items-center gap-2">
      <span class="h-2.5 w-2.5 rounded-sm" style="background:var(--color-amber);"></span>
      <span class="text-[var(--color-ink-faint)]">autopt 占用</span>
      <span class="num ml-auto font-semibold sm:ml-0">{fmtBytes(pool.used_by_autopt)}</span>
    </div>
    <div class="flex items-center gap-2">
      <span class="h-2.5 w-2.5 rounded-sm" style="background:var(--color-line);"></span>
      <span class="text-[var(--color-ink-faint)]">空闲</span>
      <span class="num ml-auto font-semibold sm:ml-0">{fmtBytes(pool.free)}</span>
    </div>
    <div class="flex items-center gap-2">
      <span class="h-2.5 w-2.5 rounded-sm" style="background:var(--color-teal);"></span>
      <span class="text-[var(--color-ink-faint)]">容量上限</span>
      <span class="num ml-auto font-semibold sm:ml-0">{pool.capacity_cap != null ? fmtBytes(pool.capacity_cap) : '无限制'}</span>
    </div>
  </div>
</div>
