<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import type { ManagedView } from '../lib/types';
  import { toasts } from '../lib/events.svelte';
  import { fmtBytes, fmtGiB } from '../lib/format';
  import PageHeader from '../components/PageHeader.svelte';
  import TorrentTable from '../components/TorrentTable.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Modal from '../components/Modal.svelte';
  import Badge from '../components/Badge.svelte';

  let all = $state<ManagedView[]>([]);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let query = $state('');
  let accountFilter = $state<string>('all');
  // 组合标签筛选（同组 OR、跨组 AND）。选中的 facet key 集合。
  let tagSel = $state<Set<string>>(new Set());

  const tagsOf = (t: ManagedView): string[] => (t.site_extra?.tags as string[]) ?? [];
  interface Facet { key: string; label: string; test: (t: ManagedView) => boolean; }
  interface FacetGroup { name: string; facets: Facet[]; }
  const STATIC_GROUPS: FacetGroup[] = [
    { name: '折扣', facets: [
      { key: 'free', label: '免费', test: (t) => tagsOf(t).some((x) => x.startsWith('dlrate_free')) },
      { key: '2xfree', label: '2x免费', test: (t) => tagsOf(t).some((x) => x.startsWith('dlrate_2xfree')) },
      { key: 'half', label: '半价', test: (t) => tagsOf(t).includes('dlrate_half') },
      { key: 'pct30', label: '3折', test: (t) => tagsOf(t).includes('dlrate_pct30') },
      { key: 'full', label: '全价', test: (t) => tagsOf(t).includes('dlrate_full') },
    ]},
    { name: '官方', facets: [
      { key: 'official', label: '官方', test: (t) => !!t.official },
      { key: 'regular', label: '非官方', test: (t) => !t.official },
    ]},
    { name: '状态', facets: [
      { key: 'protected', label: '保护', test: (t) => t.protected },
      { key: 'throttled', label: '限速中', test: (t) => tagsOf(t).includes('autopt:throttled') },
      { key: 'dlforce', label: '强制下载', test: (t) => tagsOf(t).includes('autopt:dlforce') },
      { key: 'forced', label: '魔力保活', test: (t) => tagsOf(t).includes('autopt:forced') },
      { key: 'hnr', label: 'HnR未满足', test: (t) => !t.hnr_satisfied },
    ]},
  ];
  // 动态分组：站点类型 + 下载器（按数据而定；仅当有 >1 个取值时才显示，避免单选无意义 chip）。
  const dynGroups = $derived.by<FacetGroup[]>(() => {
    const sites = [...new Set(all.map((t) => t.site_id))].sort();
    const dls = [...new Set(all.map((t) => t.downloader_id))].sort();
    const groups: FacetGroup[] = [];
    if (sites.length > 1)
      groups.push({ name: '站点类型', facets: sites.map((s) => ({ key: `site:${s}`, label: s, test: (t) => t.site_id === s })) });
    if (dls.length > 1)
      groups.push({ name: '下载器', facets: dls.map((d) => ({ key: `dl:${d}`, label: d, test: (t) => t.downloader_id === d })) });
    return groups;
  });
  const FACET_GROUPS = $derived<FacetGroup[]>([...STATIC_GROUPS, ...dynGroups]);
  function toggleFacet(k: string) {
    const n = new Set(tagSel);
    if (n.has(k)) n.delete(k); else n.add(k);
    tagSel = n;
  }
  const facetCounts = $derived.by(() => {
    const m: Record<string, number> = {};
    for (const g of FACET_GROUPS) for (const f of g.facets) m[f.key] = all.filter(f.test).length;
    return m;
  });
  let busy = $state(new Set<string>());

  const accounts = $derived([...new Set(all.map((t) => t.account_id))].sort());

  let delTarget = $state<ManagedView | null>(null);
  let deleting = $state(false);

  async function load(initial = false) {
    if (initial) loading = true;
    try {
      all = await api.torrents();
      error = null;
    } catch (e) {
      error = e instanceof Error ? e.message : '加载失败';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    load(true);
  });

  const filtered = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return all.filter((t) => {
      if (accountFilter !== 'all' && t.account_id !== accountFilter) return false;
      if (q && !t.name.toLowerCase().includes(q) && !t.site_id.toLowerCase().includes(q) && !t.account_id.toLowerCase().includes(q) && !t.downloader_id.toLowerCase().includes(q)) return false;
      // 组合标签筛选：每个「有选中项的组」内至少命中一个（OR），跨组须全部满足（AND）。
      for (const g of FACET_GROUPS) {
        const sel = g.facets.filter((f) => tagSel.has(f.key));
        if (sel.length && !sel.some((f) => f.test(t))) return false;
      }
      return true;
    });
  });

  const totalUp = $derived(all.reduce((s, t) => s + t.uploaded_bytes, 0));
  const totalSize = $derived(all.reduce((s, t) => s + t.size_gb, 0));

  function setBusy(hash: string, on: boolean) {
    const next = new Set(busy);
    if (on) next.add(hash);
    else next.delete(hash);
    busy = next;
  }

  async function toggleProtect(t: ManagedView) {
    setBusy(t.info_hash, true);
    try {
      if (t.protected) await api.unprotect(t.info_hash);
      else await api.protect(t.info_hash);
      toasts.ok(t.protected ? '已取消保护' : '已保护该种子');
      await load(false);
    } catch (e) {
      toasts.err(e instanceof ApiError ? e.message : '操作失败');
    } finally {
      setBusy(t.info_hash, false);
    }
  }

  async function confirmDelete() {
    if (!delTarget) return;
    const t = delTarget;
    deleting = true;
    setBusy(t.info_hash, true);
    try {
      await api.deleteTorrent(t.info_hash);
      toasts.ok('已删除种子及源文件');
      delTarget = null;
      await load(false);
    } catch (e) {
      toasts.err(e instanceof ApiError ? e.message : '删除失败');
    } finally {
      deleting = false;
      setBusy(t.info_hash, false);
    }
  }

</script>

<PageHeader title="在管种子" subtitle={`共 ${all.length} 个 · 占用 ${fmtGiB(totalSize, 1)} · 累计上传 ${fmtBytes(totalUp)}`}>
  {#snippet actions()}
    <button class="btn btn-ghost" onclick={() => load(true)}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-3-6.7M21 3v5h-5"/></svg>
      刷新
    </button>
  {/snippet}
</PageHeader>

<!-- controls -->
<div class="mb-4 flex flex-col gap-3 sm:flex-row sm:items-center">
  <div class="relative flex-1">
    <svg class="pointer-events-none absolute left-3 top-1/2 -translate-y-1/2" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-ink-faint)" stroke-width="2"><circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/></svg>
    <input class="field !pl-9" placeholder="搜索种子名称 / 站点 / 账号 / 下载器…" bind:value={query} />
  </div>
  {#if accounts.length > 1}
    <select class="field !w-auto" bind:value={accountFilter}>
      <option value="all">全部账号</option>
      {#each accounts as a (a)}<option value={a}>{a}</option>{/each}
    </select>
  {/if}
  {#if tagSel.size}
    <button class="btn btn-xs btn-ghost shrink-0" onclick={() => (tagSel = new Set())}>清除筛选 ({tagSel.size})</button>
  {/if}
</div>

<!-- 组合标签筛选：点击叠加（同组任一命中即算，跨组须全满足）。只显示有匹配的标签。 -->
<div class="mb-4 flex flex-wrap items-center gap-x-3 gap-y-2">
  {#each FACET_GROUPS as g (g.name)}
    {@const shown = g.facets.filter((f) => facetCounts[f.key] > 0)}
    {#if shown.length}
      <div class="flex flex-wrap items-center gap-1.5">
        <span class="text-[0.68rem] text-[var(--color-ink-faint)]">{g.name}</span>
        {#each shown as f (f.key)}
          <button
            class="btn btn-xs {tagSel.has(f.key) ? 'btn-primary' : 'btn-ghost'}"
            onclick={() => toggleFacet(f.key)}
          >{f.label} <span class="opacity-55">{facetCounts[f.key]}</span></button>
        {/each}
      </div>
    {/if}
  {/each}
</div>

{#if loading}
  <div class="flex flex-col gap-2">
    {#each Array(8) as _, i (i)}<div class="skel h-14"></div>{/each}
  </div>
{:else if error}
  <div class="panel-flat flex flex-col items-center gap-3 px-6 py-12 text-center">
    <Badge tone="danger" dot>连接错误</Badge>
    <p class="text-sm text-[var(--color-ink-dim)]">{error}</p>
    <button class="btn btn-primary" onclick={() => load(true)}>重试</button>
  </div>
{:else if filtered.length === 0}
  <EmptyState
    title={all.length === 0 ? '暂无在管种子' : '没有匹配的种子'}
    hint={all.length === 0 ? 'autopt 尚未接管任何种子，可在「配置」中接管下载器现有种子。' : '尝试调整搜索关键词或筛选条件。'}
    icon="M4 4h16v4H4zM4 10h16v4H4zM4 16h16v4H4z"
  />
{:else}
  <TorrentTable items={filtered} {busy} onprotect={toggleProtect} ondelete={(t) => (delTarget = t)} />
{/if}

<!-- delete confirm -->
<Modal open={!!delTarget} title="删除种子？" tone="danger" onclose={() => { if (!deleting) delTarget = null; }}>
  {#if delTarget}
    <p class="mb-3">该操作将从下载器中移除以下种子，并 <strong class="text-[var(--color-danger)]">同时删除磁盘上的源文件</strong>，且无法撤销：</p>
    <div class="panel-flat num break-words px-3 py-2.5 text-xs text-[var(--color-ink)]">{delTarget.name}</div>
    <div class="num mt-3 flex flex-wrap gap-x-4 gap-y-1 text-xs text-[var(--color-ink-faint)]">
      <span>大小 {fmtGiB(delTarget.size_gb)}</span>
      <span>上传 {fmtBytes(delTarget.uploaded_bytes)}</span>
      {#if !delTarget.hnr_satisfied}<span class="text-[var(--color-warn)]">⚠ HnR 尚未满足，删除可能影响账号</span>{/if}
    </div>
  {/if}
  {#snippet footer()}
    <button class="btn btn-ghost" disabled={deleting} onclick={() => (delTarget = null)}>取消</button>
    <button class="btn btn-danger-solid" disabled={deleting} onclick={confirmDelete}>
      {deleting ? '删除中…' : '确认删除'}
    </button>
  {/snippet}
</Modal>
