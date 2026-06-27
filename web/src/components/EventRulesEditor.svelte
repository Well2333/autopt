<script lang="ts">
  import type { NotifyEventSchema, NotifyEventRule, NotifyChannel, Severity } from '../lib/types';
  import Toggle from './Toggle.svelte';

  interface Props {
    events: NotifyEventSchema[];
    rules: Record<string, NotifyEventRule>;
    channels: NotifyChannel[];
    onchange: (eventId: string, rule: NotifyEventRule) => void;
    /** 定期摘要间隔（秒）——仅 summary 事件行使用。 */
    summaryIntervalSecs?: number;
    onSummaryInterval?: (secs: number) => void;
  }
  let { events, rules, channels, onchange, summaryIntervalSecs = 0, onSummaryInterval }: Props = $props();

  const evMap = $derived(new Map(events.map((e) => [e.id, e])));
  // summary 间隔的友好输入
  const sumHours = $derived(Math.floor((summaryIntervalSecs || 0) / 3600));
  const sumMins = $derived(Math.floor(((summaryIntervalSecs || 0) % 3600) / 60));
  function applySummaryInterval(h: number, m: number) {
    onSummaryInterval?.(Math.max(0, Math.round((h || 0) * 3600 + (m || 0) * 60)));
  }

  const severityOpts: { v: Severity; l: string }[] = [
    { v: 'info', l: '信息' },
    { v: 'warning', l: '警告' },
    { v: 'error', l: '错误' },
  ];
  // 最低级别：达到此严重级别才推送（info < warning < error）
  const SEVERITY_DESC: Record<string, string> = {
    info: '达到「信息」级别就推送，即全部该类事件都推。',
    warning: '仅「警告」及以上才推送，过滤掉一般信息。',
    error: '仅「错误」级别才推送，只在出问题时通知。',
  };

  // locally track which event rows have templates expanded
  let expanded = $state<Record<string, boolean>>({});

  // 未配置事件的默认值取自注册表（与后端一致），保证「UI 显示什么 = 实际是否推送」。
  // 级别也用注册表的 default_severity，而非一律 info（否则显示的是旧版未改的等级）。
  function defaultRule(id: string): NotifyEventRule {
    const ev = evMap.get(id);
    return {
      enabled: ev?.default_enabled ?? false,
      channels: [],
      min_severity: ev?.default_severity ?? 'info',
      title_template: null,
      body_template: null,
    };
  }
  function ruleOf(id: string): NotifyEventRule {
    return rules[id] ?? defaultRule(id);
  }

  function patch(id: string, p: Partial<NotifyEventRule>) {
    onchange(id, { ...ruleOf(id), ...p });
  }

  function toggleChannel(id: string, channelId: string, on: boolean) {
    const cur = ruleOf(id).channels;
    const next = on ? [...new Set([...cur, channelId])] : cur.filter((c) => c !== channelId);
    patch(id, { channels: next });
  }

  function resetTemplates(id: string) {
    patch(id, { title_template: null, body_template: null });
  }
</script>

<div class="space-y-3">
  {#each events as ev (ev.id)}
    {@const r = ruleOf(ev.id)}
    {@const open = expanded[ev.id] ?? false}
    {@const customized = !!(r.title_template || r.body_template)}
    <div class="panel-flat p-4" style={r.enabled ? '' : 'opacity:0.7;'}>
      <!-- header row -->
      <div class="flex flex-wrap items-center justify-between gap-3">
        <div class="flex items-center gap-3">
          <Toggle checked={r.enabled} onchange={(v) => patch(ev.id, { enabled: v })} />
          <div>
            <div class="flex items-center gap-2">
              <span class="text-sm font-semibold">{ev.label}</span>
              {#if customized}<span class="badge b-violet">自定义模板</span>{/if}
            </div>
            <div class="num text-[0.7rem] text-[var(--color-ink-faint)]">{ev.id}</div>
            <div class="max-w-[26rem] text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">{ev.desc}</div>
          </div>
        </div>
        <div class="flex flex-col items-end gap-1">
          <label class="flex items-center gap-1.5">
            <span class="lbl">最低级别</span>
            <select
              class="field !w-24 !py-1.5 text-xs"
              value={r.min_severity}
              onchange={(e) => patch(ev.id, { min_severity: (e.currentTarget as HTMLSelectElement).value as Severity })}
            >
              {#each severityOpts as o (o.v)}<option value={o.v} title={SEVERITY_DESC[o.v]}>{o.l}</option>{/each}
            </select>
          </label>
          <p class="max-w-[14rem] text-right text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">{SEVERITY_DESC[r.min_severity]}</p>
        </div>
      </div>

      <!-- summary interval (仅定期摘要事件) -->
      {#if ev.id === 'summary' && r.enabled}
        <div class="mt-3 border-t border-[var(--color-line-soft)] pt-3">
          <div class="lbl">推送间隔</div>
          <div class="mt-1 flex items-center gap-2">
            <input class="field !w-20" type="number" min="0" step="1" value={sumHours} oninput={(e) => applySummaryInterval(+(e.currentTarget as HTMLInputElement).value, sumMins)} />
            <span class="text-xs text-[var(--color-ink-faint)]">时</span>
            <input class="field !w-20" type="number" min="0" max="59" step="1" value={sumMins} oninput={(e) => applySummaryInterval(sumHours, +(e.currentTarget as HTMLInputElement).value)} />
            <span class="text-xs text-[var(--color-ink-faint)]">分</span>
          </div>
          <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">每隔多久推送一次概况；0 时 0 分则不推送。</p>
        </div>
      {/if}

      <!-- channel routing -->
      <div class="mt-3 border-t border-[var(--color-line-soft)] pt-3">
        <div class="lbl">路由渠道</div>
        <p class="mb-1.5 text-[0.7rem] text-[var(--color-ink-faint)]">推到哪些渠道，留空=推到全部启用渠道。</p>
        {#if channels.length === 0}
          <p class="text-xs text-[var(--color-ink-faint)]">尚未配置渠道。</p>
        {:else}
          <div class="flex flex-wrap items-center gap-1.5">
            {#each channels as ch (ch.id)}
              {@const sel = r.channels.includes(ch.id)}
              <button
                type="button"
                class="badge"
                class:b-amber={sel}
                class:b-mute={!sel}
                onclick={() => toggleChannel(ev.id, ch.id, !sel)}
              >
                {ch.id}
              </button>
            {/each}
          </div>
          <p class="mt-1.5 text-[0.7rem] text-[var(--color-ink-faint)]">
            {r.channels.length === 0 ? '未选择 = 推送到全部渠道' : `已选 ${r.channels.length} 个渠道`}
          </p>
        {/if}
      </div>

      <!-- templates toggle -->
      <div class="mt-3 border-t border-[var(--color-line-soft)] pt-3">
        <button
          type="button"
          class="flex items-center gap-1.5 text-xs font-semibold text-[var(--color-ink-dim)] hover:text-[var(--color-ink)]"
          onclick={() => (expanded = { ...expanded, [ev.id]: !open })}
        >
          <svg viewBox="0 0 24 24" width="12" height="12" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" style="transform:rotate({open ? 90 : 0}deg);transition:transform .15s;"><path d="M9 6l6 6-6 6"/></svg>
          自定义标题 / 内容模板{customized ? '（已设置）' : ''}
        </button>
        {#if !open}<p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">用 {'{占位符}'} 自定义标题/正文，留空用默认。</p>{/if}

        {#if open}
          <div class="mt-3 space-y-3">
            <div class="flex flex-wrap items-center gap-1.5">
              <span class="lbl">变量参考</span>
              {#each ev.vars as v (v.name)}
                <span class="badge b-info" title={v.desc}>{`{${v.name}}`}</span>
              {/each}
            </div>
            <label class="flex flex-col gap-1.5">
              <span class="lbl">标题模板</span>
              <input
                class="field num"
                value={r.title_template ?? ''}
                oninput={(e) => patch(ev.id, { title_template: (e.currentTarget as HTMLInputElement).value || null })}
                placeholder={ev.default_title}
              />
            </label>
            <label class="flex flex-col gap-1.5">
              <span class="lbl">内容模板</span>
              <textarea
                class="field num"
                rows="2"
                value={r.body_template ?? ''}
                oninput={(e) => patch(ev.id, { body_template: (e.currentTarget as HTMLTextAreaElement).value || null })}
                placeholder={ev.default_body}
              ></textarea>
            </label>
            <div class="flex items-center justify-between">
              <span class="text-[0.7rem] text-[var(--color-ink-faint)]">留空则使用默认模板</span>
              <button class="btn btn-ghost btn-xs" disabled={!customized} onclick={() => resetTemplates(ev.id)}>恢复默认</button>
            </div>
          </div>
        {/if}
      </div>
    </div>
  {/each}
</div>
