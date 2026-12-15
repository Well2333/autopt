<script lang="ts">
  import type { DashboardDownloader } from '../lib/types';
  import { fmtBytes, fmtRate } from '../lib/format';

  interface Props { dl: DashboardDownloader; windows?: number[]; }
  let { dl, windows = [10, 300, 3600] }: Props = $props();

  // 窗口秒数 → 友好标签（<60s 用秒；整小时用小时；整分钟用分钟）。
  function winLabel(s: number): string {
    if (s % 3600 === 0) return `${s / 3600} 小时`;
    if (s >= 60 && s % 60 === 0) return `${s / 60} 分钟`;
    return `${s}s`;
  }
  // 各档均速行：{标签, 下行, 上行}，与 windows 对齐（缺值取 0）。
  const rows = $derived(
    windows.map((s, i) => ({ label: winLabel(s), dl: dl.avg_dl?.[i] ?? 0, up: dl.avg_up?.[i] ?? 0 })),
  );

  const free = $derived(dl.free); // may be null (unknown)
  // Total reference = free + used (what's observable). capacity_cap is the
  // self-imposed ceiling autopt won't exceed.
  const total = $derived(Math.max((free ?? 0) + dl.used, 1));
  const usedPct = $derived(free == null ? 0 : (dl.used / total) * 100);
  const freePct = $derived(free == null ? 0 : ((free ?? 0) / total) * 100);
  const capPct = $derived(
    free != null && dl.capacity_cap != null ? Math.min((dl.capacity_cap / total) * 100, 100) : null,
  );
  const capUsedPct = $derived(
    dl.capacity_cap != null && dl.capacity_cap > 0 ? (dl.used / dl.capacity_cap) * 100 : null,
  );
</script>

<div class="rounded-lg border border-[var(--color-line)] p-4">
  <div class="flex flex-wrap items-center justify-between gap-2">
    <div class="flex items-center gap-2">
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="var(--color-amber)" stroke-width="2" stroke-linecap="round"><ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6"/><path d="M4 12c0 1.7 3.6 3 8 3s8-1.3 8-3"/></svg>
      <h4 class="text-sm font-bold"><span class="num">{dl.id}</span></h4>
      <span class="num text-[0.65rem] text-[var(--color-ink-faint)]">权重 {dl.weight}</span>
      <span class="rounded px-1.5 py-0.5 text-[0.6rem] font-semibold" style="color:var(--color-info);background:rgba(90,169,240,0.12);">{dl.reclaim_strategy === 'active' ? '主动回收' : '仅被动'}</span>
    </div>
    <div class="num flex items-center gap-2 text-[0.65rem] text-[var(--color-ink-faint)]">
      <span>{dl.count} 个</span>
      {#if capUsedPct != null}<span>· 占用上限 {capUsedPct.toFixed(1)}%</span>{/if}
    </div>
  </div>

  <!-- stacked bar -->
  {#if dl.tracker_health?.status === 'dns_error' || dl.tracker_health?.status === 'network_error'}
    <div role="status" class="mt-2 text-[0.7rem] text-[var(--color-amber)]">
      Tracker {dl.tracker_health.status === 'dns_error' ? '域名解析失败' : '网络连接失败'}：暂停新增和低收益回收，保留已有任务。请检查下载器主机的 DNS / 网络；连通后自动恢复。
      {#if dl.tracker_health.query_error}当前复查失败，仍保留故障保护。{/if}
    </div>
  {/if}
  <div class="num mt-2 text-[0.7rem] text-[var(--color-ink-faint)]">
    {#if dl.queue_error}
      <span class="text-[var(--color-amber)]">队列设置读取失败，暂停新增强制启动与加种</span>
    {:else if dl.queue?.enabled}
      槽位：下载 {dl.queue.max_downloads ?? '不限'} · 做种 {dl.queue.max_uploads ?? '不限'} · 总活动 {dl.queue.max_active ?? '不限'}
      <span class="ml-1">· 策略暂存 {dl.queue_held ?? 0}</span>
      {#if dl.queue.ignore_slow}<div class="mt-1 text-[var(--color-amber)]">下载器不计慢种，非托管活动数可能超出方向上限；严格限量请在下载器关闭此项。</div>{/if}
    {:else if dl.queue}
      下载器未启用排队
    {:else}
      队列设置尚未读取或下载器不支持
    {/if}
  </div>
  {#if dl.managed_budget}
    <div class="num mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">
      持种预算：{dl.managed_budget.limit ?? (dl.managed_budget_source === 'manual' ? '明确不限' : '未限制 / 设置不足')}
      {#if dl.managed_budget_source === 'manual'}（手动）
      {:else if dl.managed_budget.active_pool != null}（活动池 {dl.managed_budget.active_pool} × {dl.managed_budget.rounds} 批，受连接上限约束）
      {:else if dl.managed_budget.limit != null}（根据下载器连接设置）{/if}
      {#if dl.upload_max_idle_secs != null}<div>无有效上传最终退出：{dl.upload_max_idle_secs / 3600} 小时；保护及 H&amp;R 优先</div>{/if}
    </div>
  {/if}
  <div class="relative mt-3 h-4 w-full overflow-hidden rounded-md bg-[var(--color-void)] ring-1 ring-inset ring-[var(--color-line)]">
    {#if free == null}
      <div class="absolute inset-0" style="background:repeating-linear-gradient(135deg, var(--color-line-soft) 0 6px, var(--color-panel) 6px 12px);"></div>
    {:else}
      <div class="absolute inset-y-0 left-0 transition-[width] duration-700" style="width:{usedPct}%;background:linear-gradient(90deg,var(--color-amber),var(--color-amber-soft));"></div>
      <div class="absolute inset-y-0 transition-[width,left] duration-700" style="left:{usedPct}%;width:{freePct}%;background:repeating-linear-gradient(135deg, var(--color-line-soft) 0 6px, var(--color-panel) 6px 12px);"></div>
      {#if capPct != null && capPct < 100}
        <div class="absolute inset-y-0 w-0.5" style="left:{capPct}%;background:var(--color-teal);box-shadow:0 0 6px var(--color-teal);" title="autopt 容量上限"></div>
      {/if}
    {/if}
  </div>

  <div class="num mt-2.5 grid grid-cols-3 gap-2 text-[0.7rem]">
    <div class="flex items-center gap-1.5">
      <span class="h-2 w-2 rounded-sm" style="background:var(--color-amber);"></span>
      <span class="text-[var(--color-ink-faint)]">占用</span>
      <span class="ml-auto font-semibold">{fmtBytes(dl.used)}</span>
    </div>
    <div class="flex items-center gap-1.5">
      <span class="h-2 w-2 rounded-sm" style="background:var(--color-line);"></span>
      <span class="text-[var(--color-ink-faint)]">空闲</span>
      <span class="ml-auto font-semibold">{free == null ? '未知' : fmtBytes(free)}</span>
    </div>
    <div class="flex items-center gap-1.5">
      <span class="h-2 w-2 rounded-sm" style="background:var(--color-teal);"></span>
      <span class="text-[var(--color-ink-faint)]">上限</span>
      <span class="ml-auto font-semibold">{dl.capacity_cap != null ? fmtBytes(dl.capacity_cap) : '无限'}</span>
    </div>
  </div>

  <!-- 近一段时间平滑均速（多档：默认 T1 / 5分钟 / 1小时） -->
  <div class="num mt-2 space-y-1 border-t border-[var(--color-line-soft)] pt-2 text-[0.7rem]">
    {#each rows as r (r.label)}
      <div class="flex items-center justify-between">
        <span class="text-[0.65rem] text-[var(--color-ink-faint)]">近 {r.label}均速</span>
        <span class="flex items-center gap-3">
          <span class="font-semibold text-[var(--color-teal)]" title="下行均速">↓ {fmtRate(r.dl)}</span>
          <span class="font-semibold text-[var(--color-amber)]" title="上行均速">↑ {fmtRate(r.up)}</span>
        </span>
      </div>
    {/each}
  </div>
</div>
