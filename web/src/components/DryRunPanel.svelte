<script lang="ts">
  import type { DryRunSample } from '../lib/types';
  import { fmtGiB, fmtNum } from '../lib/format';
  import Badge from './Badge.svelte';
  import FreeTag from './FreeTag.svelte';

  interface Props {
    result: DryRunSample[] | null;
    loading: boolean;
    error: string | null;
  }
  let { result, loading, error }: Props = $props();

  const matchedCount = $derived(result ? result.filter((r) => r.matched).length : 0);
</script>

<div class="panel overflow-hidden">
  <div class="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--color-line)] px-4 py-3">
    <div class="flex items-center gap-2">
      <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-teal)" stroke-width="2" stroke-linecap="round"><path d="M9 11l3 3 8-8M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11"/></svg>
      <h3 class="text-sm font-bold">试运行预览（匹配测试）</h3>
    </div>
    {#if result}
      <span class="num text-xs text-[var(--color-ink-faint)]">
        命中 <span style="color:var(--color-teal)">{matchedCount}</span> / {result.length} 个样本
      </span>
    {/if}
  </div>

  {#if loading}
    <div class="space-y-2 p-4">{#each Array(5) as _, i (i)}<div class="skel h-10"></div>{/each}</div>
  {:else if error}
    <div class="px-4 py-8 text-center">
      <Badge tone="danger" dot>表达式错误</Badge>
      <p class="num mt-3 break-words text-xs text-[var(--color-ink-dim)]">{error}</p>
    </div>
  {:else if !result}
    <div class="flex flex-col items-center gap-2 px-4 py-10 text-center text-sm text-[var(--color-ink-faint)]">
      <svg viewBox="0 0 24 24" width="30" height="30" fill="none" stroke="currentColor" stroke-width="1.4"><circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/></svg>
      <p>点击「试运行」用站点实时种子列表测试规则会命中哪些</p>
      <p class="text-[0.7rem]">只是预览匹配结果，不会下载或删除任何内容</p>
    </div>
  {:else if result.length === 0}
    <div class="px-4 py-10 text-center text-sm text-[var(--color-ink-faint)]">站点未返回任何样本种子</div>
  {:else}
    <div class="max-h-[28rem] overflow-y-auto">
      <table class="w-full text-left text-xs">
        <thead class="sticky top-0 z-10 bg-[var(--color-panel)]">
          <tr class="border-b border-[var(--color-line)]">
            <th class="lbl px-3 py-2.5">名称</th>
            <th class="lbl px-3 py-2.5 text-right">大小</th>
            <th class="lbl px-3 py-2.5 text-right">做种/下载</th>
            <th class="lbl px-3 py-2.5 text-center">命中</th>
          </tr>
        </thead>
        <tbody>
          {#each result as r (r.torrent_id)}
            <tr
              class="border-b border-[var(--color-line-soft)] transition-colors last:border-0"
              style={r.matched ? 'background:color-mix(in srgb, var(--color-teal) 8%, transparent);' : ''}
            >
              <td class="max-w-[20rem] px-3 py-2.5">
                {#if r.detail_url}
                  <a class="truncate block font-medium hover:underline" style="color:{r.matched ? 'var(--color-ink)' : 'var(--color-ink-dim)'}" href={r.detail_url} target="_blank" rel="noopener noreferrer" title={r.name}>{r.name}</a>
                {:else}
                  <div class="truncate font-medium" style="color:{r.matched ? 'var(--color-ink)' : 'var(--color-ink-dim)'}" title={r.name}>{r.name}</div>
                {/if}
                <div class="num mt-0.5 flex flex-wrap items-center gap-2 text-[0.62rem] text-[var(--color-ink-faint)]">
                  <span>#{r.torrent_id}</span>
                  <FreeTag is_free={r.is_free} discount={r.discount} free_remaining_secs={r.free_remaining_secs} />
                  {#if r.matched && r.reason}<span class="truncate" style="color:var(--color-teal)">{r.reason}</span>{/if}
                </div>
              </td>
              <td class="num whitespace-nowrap px-3 py-2.5 text-right">{fmtGiB(r.size_gb, 1)}</td>
              <td class="num whitespace-nowrap px-3 py-2.5 text-right text-[var(--color-ink-dim)]">{fmtNum(r.seeders)} / {fmtNum(r.leechers)}</td>
              <td class="px-3 py-2.5 text-center">
                {#if r.matched}
                  <span class="inline-grid h-5 w-5 place-items-center rounded-full" style="background:color-mix(in srgb, var(--color-teal) 18%, transparent);color:var(--color-teal);">
                    <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round"><path d="M20 6 9 17l-5-5"/></svg>
                  </span>
                {:else}
                  <span class="text-[var(--color-ink-faint)]">—</span>
                {/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</div>
