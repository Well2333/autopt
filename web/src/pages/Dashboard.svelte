<script lang="ts">
  import { api } from '../lib/api';
  import type { Dashboard } from '../lib/types';
  import { fmtBytes, fmtRatio, fmtNum } from '../lib/format';
  import PageHeader from '../components/PageHeader.svelte';
  import StatCard from '../components/StatCard.svelte';
  import StorageGauge from '../components/StorageGauge.svelte';
  import Badge from '../components/Badge.svelte';

  let data = $state<Dashboard | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);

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
    return () => clearInterval(t);
  });

  const bonus = $derived(data?.profile.bonus ?? 0);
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
      <Badge tone="info" dot>回收模式 · 干跑 (DRY-RUN)</Badge>
    {:else}
      <Badge tone="danger" dot>回收模式 · 实盘 (LIVE)</Badge>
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

  <!-- storage pools -->
  <div class="mt-4 grid grid-cols-1 gap-4 xl:grid-cols-2">
    {#each data.pools as pool, i (pool.name)}
      <StorageGauge {pool} delay={240 + i * 60} />
    {/each}
  </div>
{/if}
