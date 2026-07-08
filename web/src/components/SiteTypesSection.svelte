<script lang="ts">
  import type { SiteTypeCfg, FreeWindowCfg, FreeTimeRange } from '../lib/types';
  import { fmtDurationShort } from '../lib/format';
  import Field from './Field.svelte';
  import Toggle from './Toggle.svelte';
  import CronPreset from './CronPreset.svelte';
  import EmptyState from './EmptyState.svelte';

  interface Props {
    siteTypes: SiteTypeCfg[];
    onpatch: (i: number, p: Partial<SiteTypeCfg>) => void;
  }
  let { siteTypes, onpatch }: Props = $props();

  // ---- 全站限免窗口（**按站点类型独立**：限免是单个站点的事件，多站点各有各的窗口）----
  const FW_DEFAULTS: FreeWindowCfg = { enabled: false, windows: [] };
  const nowSecs = $derived(Math.floor(Date.now() / 1000));
  const fwOf = (st: SiteTypeCfg): FreeWindowCfg => st.free_window ?? FW_DEFAULTS;
  const fwActive = (st: SiteTypeCfg): boolean => {
    const fw = fwOf(st);
    return fw.enabled && fw.windows.some((w) => w.end > w.start && nowSecs >= w.start && nowSecs < w.end);
  };
  function patchFw(i: number, st: SiteTypeCfg, p: Partial<FreeWindowCfg>) {
    onpatch(i, { free_window: { ...fwOf(st), ...p } });
  }
  // datetime-local(本地时间字符串) ⇄ unix 秒。
  function unixToLocal(secs: number): string {
    if (!secs) return '';
    const d = new Date(secs * 1000);
    const pad = (n: number) => String(n).padStart(2, '0');
    return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
  }
  function localToUnix(s: string): number {
    if (!s) return 0;
    const t = new Date(s).getTime();
    return isNaN(t) ? 0 : Math.floor(t / 1000);
  }
  function addWin(i: number, st: SiteTypeCfg) {
    const now = Math.floor(Date.now() / 1000);
    patchFw(i, st, { windows: [...fwOf(st).windows, { start: now, end: now + 24 * 3600 }] });
  }
  function updateWin(i: number, st: SiteTypeCfg, wi: number, patch: Partial<FreeTimeRange>) {
    patchFw(i, st, { windows: fwOf(st).windows.map((w, j) => (j === wi ? { ...w, ...patch } : w)) });
  }
  function removeWin(i: number, st: SiteTypeCfg, wi: number) {
    patchFw(i, st, { windows: fwOf(st).windows.filter((_, j) => j !== wi) });
  }
</script>

{#if siteTypes.length === 0}
  <EmptyState title="尚无站点类型" hint="站点类型由系统按已知站点种类提供。" />
{:else}
  <div class="space-y-5">
    {#each siteTypes as st, i (st.kind)}
      <div class="panel-flat overflow-hidden">
        <div class="flex items-center gap-2 border-b border-[var(--color-line)] px-5 py-3.5">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-info)" stroke-width="2"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a15 15 0 0 1 0 18M12 3a15 15 0 0 0 0 18"/></svg>
          <h4 class="num text-sm font-bold">{st.kind}</h4>
        </div>
        <div class="space-y-6 p-5">
          <Field label="API 基址 api_base" hint="站点 API 地址；留空=用内置默认。">
            <input class="field" value={st.api_base ?? ''} oninput={(e) => onpatch(i, { api_base: (e.currentTarget as HTMLInputElement).value || null })} placeholder="（默认）" />
          </Field>

          <div class="hairline space-y-4 pt-5">
            <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-amber)]">默认调度 (cron)</h4>
            <div class="grid gap-5 lg:grid-cols-3">
              <div class="space-y-2"><span class="lbl">扫描 scan_cron</span>
                <CronPreset value={st.scan_cron} inheritable={false} onchange={(v) => onpatch(i, { scan_cron: v ?? st.scan_cron })} />
              </div>
              <div class="space-y-2"><span class="lbl">深挖扫描 deep_scan_cron</span>
                <CronPreset value={st.deep_scan_cron} inheritable={false} onchange={(v) => onpatch(i, { deep_scan_cron: v ?? st.deep_scan_cron })} />
                <p class="text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">低频翻页挖大免费/冷门种；清空=关闭拆分（扫描回退全量）。</p>
              </div>
              <div class="space-y-2"><span class="lbl">深挖翻页数 deep_scan_pages</span>
                <input class="field" type="number" min="1" max="10" step="1" value={st.deep_scan_pages} oninput={(e) => onpatch(i, { deep_scan_pages: Math.round(+(e.currentTarget as HTMLInputElement).value) })} />
                <p class="text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">每次深挖扫描翻的页数（1–10）。</p>
              </div>
              <div class="space-y-2"><span class="lbl">回收 reclaim_cron</span>
                <CronPreset value={st.reclaim_cron} inheritable={false} onchange={(v) => onpatch(i, { reclaim_cron: v ?? st.reclaim_cron })} />
              </div>
              <div class="space-y-2"><span class="lbl">监控 monitor_cron</span>
                <CronPreset value={st.monitor_cron} inheritable={false} onchange={(v) => onpatch(i, { monitor_cron: v ?? st.monitor_cron })} />
              </div>
            </div>
          </div>

          <div class="hairline grid gap-4 pt-5 sm:grid-cols-2 lg:grid-cols-3">
            <Field label="默认最小做种时长" hint={`单位小时 · = ${fmtDurationShort(st.hnr_min_seed_secs)}`}>
              <input class="field" type="number" min="0" step="1" value={+(st.hnr_min_seed_secs / 3600).toFixed(2)} oninput={(e) => onpatch(i, { hnr_min_seed_secs: Math.round(+(e.currentTarget as HTMLInputElement).value * 3600) })} />
            </Field>
            <Field label="默认达标分享率" hint="hnr_target_ratio：做种到此分享率即满足 H&R。0=不按分享率判定。">
              <input class="field" type="number" min="0" step="0.1" value={st.hnr_target_ratio} oninput={(e) => onpatch(i, { hnr_target_ratio: +(e.currentTarget as HTMLInputElement).value })} />
            </Field>
            <div class="flex items-end">
              <div class="flex w-full items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
                <div><div class="text-sm font-semibold">使用代理 use_proxy</div><div class="text-xs text-[var(--color-ink-faint)]">连该站点是否走代理。</div></div>
                <Toggle checked={st.use_proxy} onchange={(v) => onpatch(i, { use_proxy: v })} />
              </div>
            </div>
          </div>

          <div class="hairline pt-5">
            <Field
              label="仪表盘「同站做种」明细模板 seed_count_template"
              hint={'占位符：{managed_official} {managed_regular} {nonmanaged_official} {nonmanaged_regular} {managed} {nonmanaged} {total} {cap}。留空=不显示括号明细。不同站点计数含义不同，可各自定制。'}
            >
              <input
                class="field"
                value={st.seed_count_template ?? ''}
                oninput={(e) => onpatch(i, { seed_count_template: (e.currentTarget as HTMLInputElement).value })}
                placeholder={'官方 {managed_official} · 非官方 {managed_regular} · 非托管官方 {nonmanaged_official} · 非托管非官方 {nonmanaged_regular}'}
              />
            </Field>
          </div>

          <!-- 全站限免窗口（本站点类型独立） -->
          <div class="hairline space-y-3 pt-5">
            <div class="flex items-center justify-between gap-3 rounded-lg border border-[var(--color-line)] p-3.5">
              <div class="pr-3">
                <div class="text-sm font-semibold">
                  全站限免优化（本站点）{#if fwActive(st)}<span class="ml-2 rounded bg-[var(--color-amber)] px-1.5 py-0.5 text-[0.65rem] font-bold text-black">● 当前生效中</span>{/if}
                </div>
                <div class="text-xs leading-relaxed text-[var(--color-ink-faint)]">
                  本站点（{st.kind}）开「全站限时免费」时，<b>你自己填写免费时段</b>——无需程序猜测。**此设置仅作用于本站点类型**，
                  加了其他平台互不影响。处于时段内：① 更激进搜索发现（多翻大体积 + 冷门）挖大/冷/官方高魔力种；
                  ② 偏魔力评分、放宽准入、加大每轮抓取、放宽下载带宽门控。H&R / 保留规则 / 容量上限 / 删种封顶照常保护。
                </div>
              </div>
              <Toggle checked={fwOf(st).enabled} onchange={(v) => patchFw(i, st, { enabled: v })} />
            </div>

            <div class="space-y-2">
              <div class="flex items-center justify-between">
                <span class="text-xs font-semibold text-[var(--color-ink-dim)]">免费时段（本地时间，可加多个）</span>
                <button class="btn btn-ghost btn-xs" onclick={() => addWin(i, st)}>＋ 添加时段</button>
              </div>
              {#if fwOf(st).windows.length === 0}
                <div class="rounded-lg border border-dashed border-[var(--color-line)] px-3.5 py-4 text-center text-xs text-[var(--color-ink-faint)]">
                  未设时段。本站点公布全站免费时，点「添加时段」填入开始/结束时间即可。
                </div>
              {:else}
                {#each fwOf(st).windows as w, wi (wi)}
                  {@const active = fwOf(st).enabled && w.end > w.start && nowSecs >= w.start && nowSecs < w.end}
                  <div class="flex flex-wrap items-center gap-2 rounded-lg border p-2.5" style="border-color:{active ? 'var(--color-amber)' : 'var(--color-line)'};">
                    <input type="datetime-local" class="field flex-1 text-xs" value={unixToLocal(w.start)} onchange={(e) => updateWin(i, st, wi, { start: localToUnix((e.currentTarget as HTMLInputElement).value) })} />
                    <span class="text-xs text-[var(--color-ink-faint)]">→</span>
                    <input type="datetime-local" class="field flex-1 text-xs" value={unixToLocal(w.end)} onchange={(e) => updateWin(i, st, wi, { end: localToUnix((e.currentTarget as HTMLInputElement).value) })} />
                    {#if active}<span class="rounded bg-[var(--color-amber)] px-1.5 py-0.5 text-[0.6rem] font-bold text-black">生效中</span>{:else if w.end <= nowSecs}<span class="text-[0.65rem] text-[var(--color-ink-faint)]">已过</span>{/if}
                    <button class="btn btn-ghost btn-xs text-[var(--color-danger)]" onclick={() => removeWin(i, st, wi)} aria-label="删除时段">✕</button>
                  </div>
                {/each}
              {/if}
              <p class="text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">提示：仅在你确认本站点确实全站免费时设时段——误设会在非免费时段去抢大种、消耗真实下载量。结束时间一到自动恢复常规策略。</p>
            </div>
          </div>
        </div>
      </div>
    {/each}
  </div>
{/if}
