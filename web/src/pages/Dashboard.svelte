<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import type { Dashboard } from '../lib/types';
  import { fmtBytes, fmtRatio, fmtNum, fmtRelFuture, fmtRelPast, fmtDurationShort, fmtTime } from '../lib/format';
  import { toasts } from '../lib/events.svelte';
  import { router } from '../lib/router.svelte';
  import PageHeader from '../components/PageHeader.svelte';
  import StatCard from '../components/StatCard.svelte';
  import StorageGauge from '../components/StorageGauge.svelte';
  import Badge from '../components/Badge.svelte';
  import EmptyState from '../components/EmptyState.svelte';

  let data = $state<Dashboard | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let scanning = $state(false);

  // a ticking clock so relative times refresh smoothly between fetches
  let nowMs = $state(Date.now());

  async function load(initial = false) {
    if (initial) loading = true;
    try {
      data = await api.dashboard();
      error = null;
    } catch (e) {
      error = e instanceof Error ? e.message : '加载失败';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    load(true);
    const t = setInterval(() => load(false), 15000);
    const c = setInterval(() => (nowMs = Date.now()), 1000);
    return () => { clearInterval(t); clearInterval(c); };
  });

  const bonus = $derived(data?.profile.bonus ?? 0);

  // estimated current server time: server_now drifts forward with the local clock
  let serverAnchor = $state<{ server: number; localMs: number } | null>(null);
  $effect(() => {
    if (data?.server_now != null) serverAnchor = { server: data.server_now, localMs: Date.now() };
  });
  const serverNow = $derived(
    serverAnchor ? serverAnchor.server + Math.floor((nowMs - serverAnchor.localMs) / 1000) : Math.floor(nowMs / 1000),
  );

  async function runScan() {
    if (scanning) return;
    scanning = true;
    try {
      const r = await api.scanRun();
      toasts.ok(`已触发扫描，新增 ${r?.added ?? 0} 个`);
      await load(false);
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '触发扫描失败');
    } finally {
      scanning = false;
    }
  }
</script>

<PageHeader title="仪表盘" subtitle="养种概览 · 每 15 秒自动刷新">
  {#snippet actions()}
    <button class="btn btn-ghost" onclick={() => load(true)}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-3-6.7M21 3v5h-5"/></svg>
      刷新
    </button>
  {/snippet}
</PageHeader>

{#if loading}
  <div class="grid grid-cols-2 gap-4 lg:grid-cols-4">
    {#each Array(4) as _, i (i)}<div class="skel h-32"></div>{/each}
  </div>
  <div class="mt-4 skel h-44"></div>
{:else if error}
  <div class="panel-flat flex flex-col items-center gap-3 px-6 py-12 text-center">
    <span class="badge b-danger badge-dot">连接错误</span>
    <p class="text-sm text-[var(--color-ink-dim)]">{error}</p>
    <button class="btn btn-primary" onclick={() => load(true)}>重试</button>
  </div>
{:else if data}
  <!-- status badges -->
  <div class="mb-4 flex flex-wrap items-center gap-2">
    {#if data.reclaim_mode === 'dry_run'}
      <Badge tone="info" dot>回收 · 仅模拟（不会删除）</Badge>
    {:else}
      <Badge tone="danger" dot>回收 · 实际删除（会真删）</Badge>
    {/if}
    {#if data.auto_download}
      <Badge tone="teal" dot>自动下载 · 开启</Badge>
    {:else}
      <Badge tone="mute" dot>自动下载 · 关闭</Badge>
    {/if}
  </div>

  <!-- stat cards -->
  <div class="grid grid-cols-2 gap-4 lg:grid-cols-4">
    <StatCard
      label="累计上传"
      value={fmtBytes(data.profile.uploaded).split(' ')[0]}
      unit={fmtBytes(data.profile.uploaded).split(' ')[1]}
      sub={`本周期 +${fmtBytes(data.uploaded_total)}`}
      accent="amber"
      icon="M12 19V6M6 12l6-6 6 6M5 21h14"
      delay={0}
    />
    <StatCard
      label="分享率"
      value={fmtRatio(data.profile.ratio)}
      sub={data.profile.downloaded > 0 ? `下载 ${fmtBytes(data.profile.downloaded)}` : '尚无下载量'}
      accent="teal"
      icon="M3 17l6-6 4 4 8-8M21 7h-5M21 7v5"
      delay={60}
    />
    <StatCard
      label="魔力值"
      value={fmtNum(bonus, 1)}
      sub="bonus points"
      accent="violet"
      icon="M12 2l2.4 6.9H21l-5.3 4 2 6.9L12 16l-5.7 3.8 2-6.9L3 8.9h6.6z"
      delay={120}
    />
    <StatCard
      label="在管种子"
      value={fmtNum(data.managed_count)}
      sub={`占用 ${fmtBytes(data.used_by_autopt)}`}
      accent="info"
      icon="M4 4h16v4H4zM4 10h16v4H4zM4 16h16v4H4z"
      delay={180}
    />
  </div>

  <!-- schedule / run-now strip -->
  <div class="mt-4 panel fade-up p-5" style="animation-delay:240ms;">
    <div class="flex flex-wrap items-center justify-between gap-3">
      <div class="flex items-center gap-2">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-info)" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/></svg>
        <h3 class="text-sm font-bold">运行计划</h3>
      </div>
      <button class="btn btn-primary btn-xs" disabled={scanning} onclick={runScan}>
        {#if scanning}
          <svg class="animate-spin" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-6.2-8.5"/></svg>
          扫描中…
        {:else}
          <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 3l14 9-14 9V3z"/></svg>
          立即扫描
        {/if}
      </button>
    </div>

    <div class="mt-4 grid gap-4 sm:grid-cols-2">
      <!-- scan -->
      <div class="rounded-lg border border-[var(--color-line)] p-4">
        <div class="flex items-center justify-between">
          <span class="lbl">扫描（找新种）</span>
          {#if data.scan}<span class="num text-[0.7rem] text-[var(--color-ink-faint)]">每 {fmtDurationShort(data.scan.interval_secs)}</span>{/if}
        </div>
        {#if data.scan}
          <div class="mt-2 flex items-baseline gap-2">
            <span class="num text-lg font-bold text-[var(--color-amber)]">
              {data.scan.next === 0 ? '等待首次运行' : fmtRelFuture(data.scan.next - serverNow)}
            </span>
            {#if data.scan.next > 0}<span class="num text-xs text-[var(--color-ink-faint)]">· {fmtTime(data.scan.next)}</span>{/if}
          </div>
          <div class="num mt-1 text-xs text-[var(--color-ink-faint)]">
            上次：{data.scan.last === 0 ? '尚未运行' : fmtRelPast(serverNow - data.scan.last)}
          </div>
        {:else}
          <div class="mt-2 text-xs text-[var(--color-ink-faint)]">—</div>
        {/if}
      </div>

      <!-- reclaim -->
      <div class="rounded-lg border border-[var(--color-line)] p-4">
        <div class="flex items-center justify-between">
          <span class="lbl">回收（dry-run 评估）</span>
          {#if data.reclaim}<span class="num text-[0.7rem] text-[var(--color-ink-faint)]">每 {fmtDurationShort(data.reclaim.interval_secs)}</span>{/if}
        </div>
        {#if data.reclaim}
          <div class="mt-2 flex items-baseline gap-2">
            <span class="num text-lg font-bold text-[var(--color-teal)]">
              {data.reclaim.next === 0 ? '等待首次运行' : fmtRelFuture(data.reclaim.next - serverNow)}
            </span>
            {#if data.reclaim.next > 0}<span class="num text-xs text-[var(--color-ink-faint)]">· {fmtTime(data.reclaim.next)}</span>{/if}
          </div>
          <div class="num mt-1 text-xs text-[var(--color-ink-faint)]">
            上次：{data.reclaim.last === 0 ? '尚未运行' : fmtRelPast(serverNow - data.reclaim.last)}
          </div>
        {:else}
          <div class="mt-2 text-xs text-[var(--color-ink-faint)]">—</div>
        {/if}
      </div>
    </div>
  </div>

  <!-- downloaders (per-downloader storage gauges) -->
  {#if data.pools.length === 0}
    <div class="mt-4">
      <EmptyState title="尚未配置下载器" hint="autopt 需要至少一个下载器才能养种。运行设置向导快速开始。">
        <button class="btn btn-primary" onclick={() => router.go('config')}>
          <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 3v4M3 5h4M6 17v4M4 19h4M13 3l2.5 6.5L22 12l-6.5 2.5L13 21l-2.5-6.5L4 12l6.5-2.5z"/></svg>
          前往配置 / 设置向导
        </button>
      </EmptyState>
    </div>
  {:else}
    <h2 class="mt-6 mb-3 text-sm font-bold text-[var(--color-ink-dim)]">下载器</h2>
    <div class="grid grid-cols-1 gap-4 xl:grid-cols-2">
      {#each data.pools as pool, i (pool.name)}
        <StorageGauge {pool} delay={300 + i * 60} />
      {/each}
    </div>
  {/if}
{/if}
