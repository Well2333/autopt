<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import type { Dashboard, DashboardAccount } from '../lib/types';
  import { fmtBytes, fmtRatio, fmtNum, fmtRelFuture, fmtRelPast, fmtTime } from '../lib/format';
  import { toasts } from '../lib/events.svelte';
  import { router } from '../lib/router.svelte';
  import PageHeader from '../components/PageHeader.svelte';
  import StorageGauge from '../components/StorageGauge.svelte';
  import Badge from '../components/Badge.svelte';
  import EmptyState from '../components/EmptyState.svelte';

  let data = $state<Dashboard | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let scanning = $state<string | null>(null); // account id currently scanning, '*' = all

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

  // 倒计时归零（next 已过期）时尽快重载，拿到后端刷新后的下一次时间，
  // 避免长时间停在「即将运行」。带 6s 冷却防抖。
  let overdueReloadAt = 0;
  function maybeReloadOverdue() {
    if (!data || loading) return;
    let soon = Infinity;
    for (const a of data.accounts) {
      for (const n of [a.scan?.next, a.reclaim?.next]) {
        if (n && n > 0) soon = Math.min(soon, n);
      }
    }
    if (soon !== Infinity && serverNow >= soon) {
      const t = Date.now();
      if (t - overdueReloadAt > 6000) { overdueReloadAt = t; load(false); }
    }
  }

  $effect(() => {
    load(true);
    const t = setInterval(() => load(false), 15000);
    const c = setInterval(() => { nowMs = Date.now(); maybeReloadOverdue(); }, 1000);
    return () => { clearInterval(t); clearInterval(c); };
  });

  // estimated current server time, drifting with the local clock
  let serverAnchor = $state<{ server: number; localMs: number } | null>(null);
  $effect(() => {
    if (data?.server_now != null) serverAnchor = { server: data.server_now, localMs: Date.now() };
  });
  const serverNow = $derived(
    serverAnchor ? serverAnchor.server + Math.floor((nowMs - serverAnchor.localMs) / 1000) : Math.floor(nowMs / 1000),
  );

  // global summary strip — only aggregate-meaningful metrics (NOT bonus, which is
  // per-account and meaningless summed across accounts).
  const accountCount = $derived((data?.accounts ?? []).length);
  const totalUploaded = $derived(
    (data?.accounts ?? []).reduce((s, a) => s + (a.profile?.uploaded ?? 0), 0),
  );
  const totalManaged = $derived(
    (data?.accounts ?? []).reduce((s, a) => s + a.managed_count, 0),
  );
  const totalFree = $derived.by(() => {
    let any = false;
    let sum = 0;
    for (const a of data?.accounts ?? []) {
      for (const d of a.downloaders) if (d.free != null) { any = true; sum += d.free; }
    }
    return any ? sum : null;
  });
  const totalDownloaders = $derived(
    (data?.accounts ?? []).reduce((s, a) => s + a.downloaders.length, 0),
  );
  // 累计增删（全历史，来自 audit_log）
  const addedTotal = $derived(data?.added_total ?? 0);
  const deletedTotal = $derived(data?.deleted_total ?? 0);
  // 长期观测样本累计（本地积累，供后续优化）
  const obsTotal = $derived(data?.obs_total ?? 0);

  async function runScan(accountId: string) {
    if (scanning) return;
    scanning = accountId;
    try {
      const r = await api.scanRun(accountId === '*' ? undefined : accountId);
      toasts.ok(`已触发扫描，新增 ${r?.added ?? 0} 个`);
      await load(false);
    } catch (e) {
      toasts.err(e instanceof ApiError ? e.body || e.message : '触发扫描失败');
    } finally {
      scanning = null;
    }
  }

  function nextLabel(next: number): string {
    return next === 0 ? '等待首次运行' : fmtRelFuture(next - serverNow);
  }
  function lastLabel(last: number): string {
    return last === 0 ? '尚未运行' : fmtRelPast(serverNow - last);
  }

  // 按站点模板渲染「同站做种」括号内明细（占位符替换）。
  function renderSeedCounts(a: DashboardAccount): string {
    const sc = a.seed_counts;
    const total = a.managed_count + (a.nonmanaged_same_site ?? 0);
    const vals: Record<string, number> = {
      total,
      cap: a.seed_cap ?? 0,
      managed: a.managed_count,
      nonmanaged: a.nonmanaged_same_site ?? 0,
      managed_official: sc?.managed_official ?? 0,
      managed_regular: sc?.managed_regular ?? 0,
      nonmanaged_official: sc?.nonmanaged_official ?? 0,
      nonmanaged_regular: sc?.nonmanaged_regular ?? 0,
    };
    return (a.seed_count_template ?? '').replace(/\{(\w+)\}/g, (_, k) => String(vals[k] ?? ''));
  }

  function dlFree(a: DashboardAccount): number | null {
    let any = false;
    let sum = 0;
    for (const d of a.downloaders) {
      if (d.free != null) { any = true; sum += d.free; }
    }
    return any ? sum : null;
  }
  function dlUsed(a: DashboardAccount): number {
    return a.downloaders.reduce((s, d) => s + d.used, 0);
  }
</script>

<PageHeader title="仪表盘" subtitle="账号养种概览 · 每 15 秒自动刷新">
  {#snippet actions()}
    {#if data && data.accounts.length > 1}
      <button class="btn btn-ghost" disabled={!!scanning} onclick={() => runScan('*')}>
        {scanning === '*' ? '扫描中…' : '扫描全部'}
      </button>
    {/if}
    <button class="btn btn-ghost" onclick={() => load(true)}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-3-6.7M21 3v5h-5"/></svg>
      刷新
    </button>
  {/snippet}
</PageHeader>

{#if loading}
  <div class="space-y-4">
    {#each Array(2) as _, i (i)}<div class="skel h-60"></div>{/each}
  </div>
{:else if error}
  <div class="panel-flat flex flex-col items-center gap-3 px-6 py-12 text-center">
    <Badge tone="danger" dot>连接错误</Badge>
    <p class="text-sm text-[var(--color-ink-dim)]">{error}</p>
    <button class="btn btn-primary" onclick={() => load(true)}>重试</button>
  </div>
{:else if data && data.accounts.length === 0}
  <EmptyState title="尚未配置账号" hint="autopt 以账号为核心养种单元，至少需要一个账号才能开始。">
    <button class="btn btn-primary" onclick={() => router.go('accounts')}>前往「账号」配置</button>
  </EmptyState>
{:else if data}
  <!-- global summary strip — synthetic, aggregate-meaningful metrics only -->
  <div class="mb-5 grid grid-cols-2 gap-3 sm:grid-cols-4">
    <div class="panel-flat px-4 py-3">
      <div class="lbl">养号账号</div>
      <div class="num mt-1 text-lg font-bold text-[var(--color-ink)]">{fmtNum(accountCount)}<span class="ml-1 text-xs font-normal text-[var(--color-ink-faint)]">个 · {fmtNum(totalDownloaders)} 下载器</span></div>
    </div>
    <div class="panel-flat px-4 py-3">
      <div class="lbl">累计上传</div>
      <div class="num mt-1 text-lg font-bold text-[var(--color-amber)]">{fmtBytes(totalUploaded)}</div>
    </div>
    <div class="panel-flat px-4 py-3">
      <div class="lbl">在管种子</div>
      <div class="num mt-1 text-lg font-bold text-[var(--color-info)]">{fmtNum(totalManaged)}</div>
      <div class="num mt-0.5 text-[0.7rem] text-[var(--color-ink-faint)]">
        累计 <span class="text-[var(--color-teal)]">+{fmtNum(addedTotal)}</span> 加 · <span class="text-[var(--color-danger)]">−{fmtNum(deletedTotal)}</span> 删
      </div>
      {#if obsTotal > 0}
        <div class="num mt-0.5 text-[0.7rem] text-[var(--color-ink-faint)]" title="本地长期观测样本，用于后续数据分析与调参（不外发）">
          观测样本 <span class="text-[var(--color-violet)]">{fmtNum(obsTotal)}</span> 条
        </div>
      {/if}
    </div>
    <div class="panel-flat px-4 py-3">
      <div class="lbl">合计空闲空间</div>
      <div class="num mt-1 text-lg font-bold text-[var(--color-teal)]">{totalFree == null ? '未知' : fmtBytes(totalFree)}</div>
    </div>
  </div>

  <div class="space-y-4">
    {#each data.accounts as acc, i (acc.id)}
      <section class="panel fade-up overflow-hidden" style="animation-delay:{i * 60}ms;">
        <!-- header -->
        <div class="flex flex-wrap items-center justify-between gap-3 border-b border-[var(--color-line)] px-5 py-4">
          <div class="flex items-center gap-2.5">
            <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-amber)" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="8" r="4"/><path d="M4 21c0-4 4-6 8-6s8 2 8 6"/></svg>
            <button type="button" class="num text-base font-bold hover:text-[var(--color-amber)] hover:underline" title="打开该账号设置卡" onclick={() => router.go('accounts', { acct: acc.id })}>{acc.id}</button>
            <Badge tone="info">{acc.kind}</Badge>
          </div>
          <button class="btn btn-primary btn-xs" disabled={!!scanning} onclick={() => runScan(acc.id)}>
            {#if scanning === acc.id}
              <svg class="animate-spin" viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-6.2-8.5"/></svg>
              扫描中…
            {:else}
              <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 3l14 9-14 9V3z"/></svg>
              立即扫描
            {/if}
          </button>
        </div>

        <div class="space-y-5 p-5">
          <!-- profile -->
          {#if acc.profile}
            <div class="grid grid-cols-2 gap-3 sm:grid-cols-4">
              <div><div class="lbl">上传</div><div class="num mt-1 text-base font-bold text-[var(--color-amber)]">{fmtBytes(acc.profile.uploaded)}</div></div>
              <div><div class="lbl">分享率</div><div class="num mt-1 text-base font-bold" style="color:{acc.profile.ratio >= 1 ? 'var(--color-teal)' : 'var(--color-ink)'}">{fmtRatio(acc.profile.ratio)}</div></div>
              <div><div class="lbl">魔力</div><div class="num mt-1 text-base font-bold text-[var(--color-violet)]">{fmtNum(acc.profile.bonus, 1)}</div></div>
              <div><div class="lbl">在管种子</div><div class="num mt-1 text-base font-bold text-[var(--color-info)]">{fmtNum(acc.managed_count)}</div></div>
            </div>
          {:else}
            <div class="num text-xs text-[var(--color-ink-faint)]">账号资料尚不可用（可能尚未首次扫描或 API 密钥未配置）。在管种子 {fmtNum(acc.managed_count)}。</div>
          {/if}

          <!-- seed cap (50 做种上限) awareness：括号内明细按站点类型模板显示（用户可在全局设置自定义）。 -->
          {#if acc.seed_cap}
            {@const totalSeeds = acc.managed_count + (acc.nonmanaged_same_site ?? 0)}
            {@const saturated = totalSeeds >= acc.seed_cap}
            <div class="num flex flex-wrap items-center gap-x-2 gap-y-1 text-[0.72rem]">
              <span class="text-[var(--color-ink-dim)]">同站做种</span>
              <span class="font-semibold" style="color:{saturated ? 'var(--color-warn)' : 'var(--color-ink)'}">{fmtNum(totalSeeds)} / {acc.seed_cap}</span>
              {#if acc.seed_count_template && acc.seed_counts}
                <span class="text-[var(--color-ink-faint)]">（{renderSeedCounts(acc)}）</span>
              {/if}
            </div>
          {/if}

          <!-- schedule — compact inline strip -->
          <div class="num flex flex-wrap items-center gap-x-5 gap-y-1.5 text-xs">
            <span class="flex items-center gap-1.5">
              <span class="h-1.5 w-1.5 rounded-full bg-[var(--color-amber)]"></span>
              <span class="text-[var(--color-ink-dim)]">下次扫描</span>
              <span class="font-semibold text-[var(--color-amber)]">{nextLabel(acc.scan.next)}</span>
              {#if acc.scan.next > 0}<span class="text-[var(--color-ink-faint)]">· {fmtTime(acc.scan.next)}</span>{/if}
            </span>
            <span class="flex items-center gap-1.5">
              <span class="h-1.5 w-1.5 rounded-full bg-[var(--color-teal)]"></span>
              <span class="text-[var(--color-ink-dim)]">下次回收</span>
              <span class="font-semibold text-[var(--color-teal)]">{nextLabel(acc.reclaim.next)}</span>
              {#if acc.reclaim.next > 0}<span class="text-[var(--color-ink-faint)]">· {fmtTime(acc.reclaim.next)}</span>{/if}
            </span>
          </div>

          <!-- downloaders — live storage monitoring -->
          {#if acc.downloaders.length}
            <div class="space-y-2.5">
              <div class="flex items-center justify-between">
                <span class="lbl">下载器存储 · {acc.downloaders.length}</span>
                <span class="num text-[0.7rem] text-[var(--color-ink-faint)]">合计占用 {fmtBytes(dlUsed(acc))} · 空闲 {dlFree(acc) == null ? '未知' : fmtBytes(dlFree(acc))}</span>
              </div>
              <div class="grid gap-3 lg:grid-cols-2">
                {#each acc.downloaders as dl (dl.id)}
                  <button type="button" class="w-full text-left transition hover:brightness-110" title="打开该下载器设置卡" onclick={() => router.go('accounts', { acct: acc.id, dl: dl.id })}>
                    <StorageGauge {dl} windows={data?.speed_windows_secs ?? [10, 300, 3600]} />
                  </button>
                {/each}
              </div>
            </div>
          {/if}
        </div>
      </section>
    {/each}
  </div>
{/if}
