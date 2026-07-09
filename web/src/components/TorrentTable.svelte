<script lang="ts">
  import type { ManagedView } from '../lib/types';
  import { fmtBytes, fmtDuration, fmtRatio, fmtGiB, fmtRate } from '../lib/format';
  import { stateMeta } from '../lib/states';
  import Badge from './Badge.svelte';
  import FreeTag from './FreeTag.svelte';

  interface Props {
    items: ManagedView[];
    busy: Set<string>;
    onprotect: (t: ManagedView) => void;
    ondelete: (t: ManagedView) => void;
  }
  let { items, busy, onprotect, ondelete }: Props = $props();
</script>

<!-- ===== desktop table ===== -->
<div class="panel hidden overflow-hidden md:block">
  <div class="overflow-x-auto">
    <table class="w-full border-collapse text-sm">
      <thead>
        <tr class="border-b border-[var(--color-line)] text-left">
          {#each ['名称', '账号 / 下载器', '大小', '状态', '已做种', '分享率', '上传量', 'HnR', '保护', ''] as h, i (i)}
            <th class="lbl whitespace-nowrap px-3 py-3 font-semibold" class:text-right={i >= 2 && i <= 6}>{h}</th>
          {/each}
        </tr>
      </thead>
      <tbody>
        {#each items as t (t.account_id + ":" + t.downloader_id + ":" + t.info_hash)}
          {@const sm = stateMeta(t.state)}
          {@const b = busy.has(t.info_hash)}
          <tr class="group border-b border-[var(--color-line-soft)] transition-colors last:border-0 hover:bg-[var(--color-panel-2)]/50" class:opacity-50={b}>
            <td class="max-w-[22rem] px-3 py-3">
              {#if t.detail_url}
                <a class="truncate block font-medium text-[var(--color-ink)] hover:text-[var(--color-amber)] hover:underline" href={t.detail_url} target="_blank" rel="noopener noreferrer" title={t.name}>{t.name}</a>
              {:else}
                <div class="truncate font-medium text-[var(--color-ink)]" title={t.name}>{t.name}</div>
              {/if}
              <div class="num mt-0.5 flex items-center gap-2 text-[0.68rem] text-[var(--color-ink-faint)]">
                <span>{t.site_id}</span>
                <FreeTag is_free={t.is_free} discount={t.discount} free_remaining_secs={t.free_remaining_secs} />
                {#if t.upload_speed > 0}<span style="color:var(--color-amber)">↑ {fmtRate(t.upload_speed)}</span>{/if}
              </div>
            </td>
            <td class="num whitespace-nowrap px-3 py-3 text-xs text-[var(--color-ink-dim)]">{t.account_id} / {t.downloader_id}</td>
            <td class="num whitespace-nowrap px-3 py-3 text-right">{fmtGiB(t.size_gb)}</td>
            <td class="px-3 py-3 text-right"><Badge tone={sm.tone}>{sm.label}</Badge></td>
            <td class="num whitespace-nowrap px-3 py-3 text-right">{fmtDuration(t.seeding_secs)}</td>
            <td class="num whitespace-nowrap px-3 py-3 text-right" style="color:{t.ratio >= 1 ? 'var(--color-teal)' : 'var(--color-ink)'}">{fmtRatio(t.ratio)}</td>
            <td class="num whitespace-nowrap px-3 py-3 text-right">{fmtBytes(t.uploaded_bytes)}</td>
            <td class="px-3 py-3 text-center">
              {#if t.hnr_satisfied}<Badge tone="teal">已满足</Badge>{:else}<Badge tone="warn">未满足</Badge>{/if}
            </td>
            <td class="px-3 py-3 text-center">
              {#if t.protected}<Badge tone="info" dot>已保护</Badge>{:else}<span class="text-[var(--color-ink-faint)]">—</span>{/if}
            </td>
            <td class="px-3 py-3">
              <div class="flex items-center justify-end gap-1.5 opacity-60 transition-opacity group-hover:opacity-100">
                <button class="btn btn-ghost btn-xs" disabled={b} onclick={() => onprotect(t)}>
                  {t.protected ? '取消保护' : '保护'}
                </button>
                <button class="btn btn-danger btn-xs" disabled={b} onclick={() => ondelete(t)} aria-label="删除">删除</button>
              </div>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
</div>

<!-- ===== mobile cards ===== -->
<div class="flex flex-col gap-3 md:hidden">
  {#each items as t (t.account_id + ":" + t.downloader_id + ":" + t.info_hash)}
    {@const sm = stateMeta(t.state)}
    {@const b = busy.has(t.info_hash)}
    <div class="panel-flat p-4" class:opacity-50={b}>
      <div class="flex items-start justify-between gap-2">
        <div class="min-w-0 flex-1">
          {#if t.detail_url}
            <a class="break-words text-sm font-semibold leading-snug text-[var(--color-ink)] hover:text-[var(--color-amber)] hover:underline" href={t.detail_url} target="_blank" rel="noopener noreferrer">{t.name}</a>
          {:else}
            <div class="break-words text-sm font-semibold leading-snug">{t.name}</div>
          {/if}
          <div class="num mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-[0.68rem] text-[var(--color-ink-faint)]">
            <span>{t.account_id} / {t.downloader_id}</span>
            <FreeTag is_free={t.is_free} discount={t.discount} free_remaining_secs={t.free_remaining_secs} />
            {#if t.upload_speed > 0}<span style="color:var(--color-amber)">↑ {fmtRate(t.upload_speed)}</span>{/if}
          </div>
        </div>
        <Badge tone={sm.tone}>{sm.label}</Badge>
      </div>

      <dl class="num mt-3 grid grid-cols-2 gap-x-4 gap-y-2 text-xs">
        <div class="flex justify-between"><dt class="text-[var(--color-ink-faint)]">大小</dt><dd>{fmtGiB(t.size_gb)}</dd></div>
        <div class="flex justify-between"><dt class="text-[var(--color-ink-faint)]">分享率</dt><dd style="color:{t.ratio >= 1 ? 'var(--color-teal)' : 'inherit'}">{fmtRatio(t.ratio)}</dd></div>
        <div class="flex justify-between"><dt class="text-[var(--color-ink-faint)]">已做种</dt><dd>{fmtDuration(t.seeding_secs)}</dd></div>
        <div class="flex justify-between"><dt class="text-[var(--color-ink-faint)]">上传量</dt><dd>{fmtBytes(t.uploaded_bytes)}</dd></div>
      </dl>

      <div class="mt-3 flex flex-wrap items-center gap-2">
        {#if t.hnr_satisfied}<Badge tone="teal">HnR 已满足</Badge>{:else}<Badge tone="warn">HnR 未满足</Badge>{/if}
        {#if t.protected}<Badge tone="info" dot>已保护</Badge>{/if}
      </div>

      <div class="mt-3 flex gap-2 border-t border-[var(--color-line-soft)] pt-3">
        <button class="btn btn-ghost btn-xs flex-1" disabled={b} onclick={() => onprotect(t)}>{t.protected ? '取消保护' : '保护'}</button>
        <button class="btn btn-danger btn-xs flex-1" disabled={b} onclick={() => ondelete(t)}>立即删除</button>
      </div>
    </div>
  {/each}
</div>
