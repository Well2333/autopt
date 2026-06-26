<script lang="ts">
  import { configStore } from '../lib/config.svelte';
  import type { SiteTypeCfg } from '../lib/types';
  import { fmtDurationShort } from '../lib/format';
  import PageHeader from '../components/PageHeader.svelte';
  import Badge from '../components/Badge.svelte';
  import SaveStatus from '../components/SaveStatus.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import Field from '../components/Field.svelte';
  import Toggle from '../components/Toggle.svelte';
  import CronPreset from '../components/CronPreset.svelte';

  $effect(() => {
    configStore.load();
    return () => configStore.flush();
  });

  const cfg = $derived(configStore.cfg);

  function patch(i: number, p: Partial<SiteTypeCfg>) {
    if (!cfg) return;
    cfg.site_types[i] = { ...cfg.site_types[i], ...p };
    configStore.touch();
  }
</script>

<PageHeader title="站点类型" subtitle="每种站点（如 mteam）的默认计划与 HnR — 账号未单独设置时继承这里">
  {#snippet actions()}
    <SaveStatus status={configStore.status} />
    <button class="btn btn-ghost" onclick={() => configStore.load()}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-3-6.7M21 3v5h-5"/></svg>
      刷新
    </button>
  {/snippet}
</PageHeader>

{#if configStore.loading}
  <div class="space-y-4">{#each Array(1) as _, i (i)}<div class="skel h-72"></div>{/each}</div>
{:else if configStore.error}
  <div class="panel-flat flex flex-col items-center gap-3 px-6 py-12 text-center">
    <Badge tone="danger" dot>加载错误</Badge>
    <p class="text-sm text-[var(--color-ink-dim)]">{configStore.error}</p>
    <button class="btn btn-primary" onclick={() => configStore.load()}>重试</button>
  </div>
{:else if cfg && cfg.site_types.length === 0}
  <EmptyState title="尚无站点类型" hint="站点类型由后端按已知站点种类提供。" />
{:else if cfg}
  <div class="space-y-4">
    {#each cfg.site_types as st, i (st.kind)}
      <section class="panel overflow-hidden">
        <div class="flex items-center gap-2 border-b border-[var(--color-line)] px-5 py-4">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-info)" stroke-width="2"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a15 15 0 0 1 0 18M12 3a15 15 0 0 0 0 18"/></svg>
          <h3 class="num text-sm font-bold">{st.kind}</h3>
        </div>
        <div class="space-y-6 p-5">
          <Field label="API 基址 api_base" hint="站点 API 地址；留空=用内置默认。">
            <input class="field" value={st.api_base ?? ''} oninput={(e) => patch(i, { api_base: (e.currentTarget as HTMLInputElement).value || null })} placeholder="（默认）" />
          </Field>

          <div class="hairline space-y-4 pt-5">
            <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-amber)]">默认调度 (cron)</h4>
            <div class="grid gap-5 lg:grid-cols-3">
              <div class="space-y-2"><span class="lbl">扫描 scan_cron</span>
                <CronPreset value={st.scan_cron} inheritable={false} onchange={(v) => patch(i, { scan_cron: v ?? st.scan_cron })} />
              </div>
              <div class="space-y-2"><span class="lbl">回收 reclaim_cron</span>
                <CronPreset value={st.reclaim_cron} inheritable={false} onchange={(v) => patch(i, { reclaim_cron: v ?? st.reclaim_cron })} />
              </div>
              <div class="space-y-2"><span class="lbl">监控 monitor_cron</span>
                <CronPreset value={st.monitor_cron} inheritable={false} onchange={(v) => patch(i, { monitor_cron: v ?? st.monitor_cron })} />
              </div>
            </div>
          </div>

          <div class="hairline grid gap-4 pt-5 sm:grid-cols-3">
            <Field label="默认最小做种时长 (小时)" hint={`= ${fmtDurationShort(st.hnr_min_seed_secs)}`}>
              <input class="field" type="number" min="0" step="1" value={+(st.hnr_min_seed_secs / 3600).toFixed(2)} oninput={(e) => patch(i, { hnr_min_seed_secs: Math.round(+(e.currentTarget as HTMLInputElement).value * 3600) })} />
            </Field>
            <Field label="默认目标分享率 hnr_target_ratio" hint="0=不按分享率判定。">
              <input class="field" type="number" min="0" step="0.1" value={st.hnr_target_ratio} oninput={(e) => patch(i, { hnr_target_ratio: +(e.currentTarget as HTMLInputElement).value })} />
            </Field>
            <div class="flex items-end">
              <div class="flex w-full items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
                <div><div class="text-sm font-semibold">使用代理 use_proxy</div><div class="text-xs text-[var(--color-ink-faint)]">连该站点是否走代理。</div></div>
                <Toggle checked={st.use_proxy} onchange={(v) => patch(i, { use_proxy: v })} />
              </div>
            </div>
          </div>
        </div>
      </section>
    {/each}
  </div>
{/if}
