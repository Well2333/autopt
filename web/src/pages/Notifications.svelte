<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import type { NotifySchema, NotifyConfig, NotifyChannel, NotifyEventRule } from '../lib/types';
  import { toasts } from '../lib/events.svelte';
  import { AutoSaver } from '../lib/autosave.svelte';
  import PageHeader from '../components/PageHeader.svelte';
  import Badge from '../components/Badge.svelte';
  import Field from '../components/Field.svelte';
  import Toggle from '../components/Toggle.svelte';
  import SaveStatus from '../components/SaveStatus.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import ChannelForm from '../components/ChannelForm.svelte';
  import EventRulesEditor from '../components/EventRulesEditor.svelte';
  import Modal from '../components/Modal.svelte';

  let schema = $state<NotifySchema | null>(null);
  let cfg = $state<NotifyConfig | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let baseline = $state('');

  // summary interval friendly input
  let summaryHours = $state(0);
  let summaryMins = $state(0);

  let chForm = $state<{ open: boolean; channel: NotifyChannel | null }>({ open: false, channel: null });
  let deleteTarget = $state<NotifyChannel | null>(null);
  let testing = $state<string | null>(null);

  // telegram tunnel (informational)
  let tunnel = $state<{ active: boolean; url?: string; expires_at?: number } | null>(null);
  const hasTelegram = $derived(!!cfg?.channels.some((c) => c.kind === 'telegram'));

  function kindLabel(kind: string): string {
    return schema?.channel_kinds.find((k) => k.kind === kind)?.label ?? kind;
  }

  // ---- persistence ----
  // PUT the full config. Strip has_<secret> markers (server expects plaintext or omission).
  async function persist(snap: NotifyConfig): Promise<void> {
    const out = structuredClone(snap) as NotifyConfig;
    for (const ch of out.channels) {
      for (const k of Object.keys(ch.settings)) {
        if (k.startsWith('has_')) delete ch.settings[k];
      }
    }
    await api.saveNotifications(out);
    baseline = JSON.stringify($state.snapshot(cfg));
  }

  // debounced auto-save for global toggle / summary interval / event rules
  const saver = new AutoSaver<NotifyConfig>((snap) => persist(snap));
  $effect(() => () => saver.dispose());

  function autosave() {
    if (!cfg) return;
    const snap = structuredClone($state.snapshot(cfg)) as NotifyConfig;
    if (JSON.stringify(snap) === baseline) return;
    saver.schedule(snap);
  }

  // explicit immediate save (channel add/edit/delete modals)
  async function persistNow() {
    if (!cfg) return;
    const snap = structuredClone($state.snapshot(cfg)) as NotifyConfig;
    try {
      await persist(snap);
      await load();
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '保存失败');
      throw e;
    }
  }

  function applySummary() {
    if (!cfg) return;
    const secs = Math.max(0, Math.round((summaryHours || 0) * 3600 + (summaryMins || 0) * 60));
    cfg = { ...cfg, summary_interval_secs: secs };
    autosave();
  }
  function syncSummaryInputs() {
    const secs = cfg?.summary_interval_secs ?? 0;
    summaryHours = Math.floor(secs / 3600);
    summaryMins = Math.floor((secs % 3600) / 60);
  }

  async function load() {
    loading = true;
    try {
      const [s, c] = await Promise.all([api.notifySchema(), api.notifications()]);
      schema = s;
      cfg = c;
      baseline = JSON.stringify($state.snapshot(c));
      syncSummaryInputs();
      error = null;
      // best-effort tunnel status; ignore failures
      api.tunnel().then((t) => (tunnel = t)).catch(() => (tunnel = null));
    } catch (e) {
      error = e instanceof Error ? e.message : '加载失败';
    } finally {
      loading = false;
    }
  }

  $effect(() => { load(); });

  // ---- channels (explicit, immediate persistence) ----
  let deleting = $state(false);

  async function saveChannel(ch: NotifyChannel) {
    if (!cfg) return;
    const idx = cfg.channels.findIndex((c) => c.id === ch.id);
    const channels = [...cfg.channels];
    if (idx >= 0) {
      // preserve has_<secret> markers when secret left blank, by merging redacted settings
      const prev = channels[idx].settings;
      const merged: Record<string, unknown> = { ...ch.settings };
      for (const k of Object.keys(prev)) {
        if (k.startsWith('has_') && !(k.slice(4) in merged)) merged[k] = prev[k];
      }
      channels[idx] = { ...ch, settings: merged };
    } else {
      channels.push(ch);
    }
    cfg = { ...cfg, channels };
    try {
      await persistNow();
      toasts.ok(idx >= 0 ? '渠道已更新' : '渠道已添加');
    } catch {
      /* toast already shown; load() not reached, local state retained for retry */
    }
  }

  async function confirmDelete() {
    if (!cfg || !deleteTarget) return;
    deleting = true;
    cfg = { ...cfg, channels: cfg.channels.filter((c) => c.id !== deleteTarget!.id) };
    deleteTarget = null;
    try {
      await persistNow();
      toasts.ok('渠道已删除');
    } catch {
      /* toast already shown */
    } finally {
      deleting = false;
    }
  }

  function channelSummary(ch: NotifyChannel): string {
    const s = ch.settings;
    const parts: string[] = [];
    const push = (label: string, v: unknown) => {
      if (v == null || v === '' || (Array.isArray(v) && v.length === 0)) return;
      parts.push(`${label}: ${Array.isArray(v) ? v.join(',') : v}`);
    };
    switch (ch.kind) {
      case 'telegram':
        push('chat', s.chat_ids);
        if (s.has_token) parts.push('token: ✓');
        break;
      case 'webhook':
        push('url', s.url);
        break;
      case 'bark':
        push('key', s.device_key);
        if (s.base) push('base', s.base);
        break;
      case 'ntfy':
        push('topic', s.topic);
        if (s.server) push('server', s.server);
        if (s.has_token) parts.push('token: ✓');
        break;
      case 'smtp':
        push('host', s.host);
        push('port', s.port);
        push('to', s.to);
        break;
      default:
        break;
    }
    return parts.join(' · ');
  }

  async function testChannel(ch: NotifyChannel) {
    if (saver.status === 'saving') {
      toasts.info('正在保存更改，请稍候再发送测试');
      return;
    }
    testing = ch.id;
    try {
      await api.testChannel(ch.id);
      toasts.ok(`已通过「${ch.id}」发送测试消息`);
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '测试发送失败');
    } finally {
      testing = null;
    }
  }

  // ---- events ----
  function setEventRule(eventId: string, rule: NotifyEventRule) {
    if (!cfg) return;
    cfg = { ...cfg, events: { ...cfg.events, [eventId]: rule } };
    autosave();
  }

  function setEnabled(v: boolean) {
    if (!cfg) return;
    cfg = { ...cfg, enabled: v };
    autosave();
  }
</script>

<PageHeader title="通知" subtitle="渠道、事件规则与推送策略">
  {#snippet actions()}
    <SaveStatus status={saver.status} />
    <button class="btn btn-ghost" onclick={load}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-3-6.7M21 3v5h-5"/></svg>
      刷新
    </button>
  {/snippet}
</PageHeader>

{#if loading}
  <div class="space-y-4">
    <div class="skel h-28"></div>
    <div class="skel h-64"></div>
    <div class="skel h-96"></div>
  </div>
{:else if error}
  <div class="panel-flat flex flex-col items-center gap-3 px-6 py-12 text-center">
    <Badge tone="danger" dot>加载错误</Badge>
    <p class="text-sm text-[var(--color-ink-dim)]">{error}</p>
    <button class="btn btn-primary" onclick={load}>重试</button>
  </div>
{:else if cfg && schema}
  <div class="space-y-5">
    <!-- 全局 -->
    <section class="panel overflow-hidden">
      <div class="flex items-center gap-2 border-b border-[var(--color-line)] px-5 py-4">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-amber)" stroke-width="2" stroke-linecap="round"><path d="M12 2a6 6 0 0 0-6 6c0 4-1.5 5.5-2.5 6.5C3 15 3 16 4 16h16c1 0 1-1 .5-1.5C19.5 13.5 18 12 18 8a6 6 0 0 0-6-6z"/></svg>
        <h3 class="text-sm font-bold">全局</h3>
      </div>
      <div class="space-y-4 p-5">
        <div class="flex items-center justify-between rounded-lg border p-3.5" style="border-color:{cfg.enabled ? 'rgba(52,211,181,0.35)' : 'var(--color-line)'};background:{cfg.enabled ? 'rgba(52,211,181,0.05)' : 'transparent'};">
          <div>
            <div class="text-sm font-semibold">启用通知 (enabled)</div>
            <div class="text-xs text-[var(--color-ink-faint)]">通知系统总开关，关闭后所有渠道与事件均不推送。</div>
          </div>
          <Toggle checked={cfg.enabled} onchange={setEnabled} label={cfg.enabled ? '已启用' : '已停用'} />
        </div>

        <div class="grid gap-4 sm:grid-cols-2">
          <Field label="摘要间隔 (summary_interval)" hint={cfg.summary_interval_secs > 0 ? `每隔多久推送一次概况摘要；当前每 ${summaryHours} 小时 ${summaryMins} 分钟一次。` : '每隔多久推送一次概况摘要；设为 0 则不推送定期摘要。'}>
            <div class="flex items-center gap-2">
              <input class="field" type="number" min="0" step="1" bind:value={summaryHours} oninput={applySummary} />
              <span class="text-xs text-[var(--color-ink-faint)]">时</span>
              <input class="field" type="number" min="0" max="59" step="1" bind:value={summaryMins} oninput={applySummary} />
              <span class="text-xs text-[var(--color-ink-faint)]">分</span>
            </div>
          </Field>
        </div>
      </div>
    </section>

    <!-- 渠道 -->
    <section class="panel overflow-hidden">
      <div class="flex items-center justify-between border-b border-[var(--color-line)] px-5 py-4">
        <div class="flex items-center gap-2">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-info)" stroke-width="2" stroke-linecap="round"><path d="M4 4h16v12H5.2L4 17.2V4z"/></svg>
          <h3 class="text-sm font-bold">渠道 · {cfg.channels.length}</h3>
        </div>
        <button class="btn btn-primary btn-xs" onclick={() => (chForm = { open: true, channel: null })}>+ 添加渠道</button>
      </div>
      {#if cfg.channels.length === 0}
        <div class="p-5"><EmptyState title="尚未配置渠道" hint="添加 Telegram、Webhook、Bark、ntfy 或邮件渠道以接收通知。" /></div>
      {:else}
        <div class="grid gap-3 p-4 lg:grid-cols-2">
          {#each cfg.channels as ch (ch.id)}
            <div class="panel-flat p-4">
              <div class="flex items-start justify-between gap-3">
                <div class="min-w-0">
                  <div class="flex items-center gap-2">
                    <span class="font-semibold">{ch.id}</span>
                    {#if ch.enabled}<Badge tone="teal" dot>启用</Badge>{:else}<Badge tone="mute">停用</Badge>{/if}
                  </div>
                  <div class="num mt-1 space-y-0.5 text-xs text-[var(--color-ink-faint)]">
                    <div>{kindLabel(ch.kind)}</div>
                    {#if channelSummary(ch)}<div class="break-all">{channelSummary(ch)}</div>{/if}
                  </div>
                </div>
                <button class="btn btn-ghost btn-xs shrink-0" onclick={() => (chForm = { open: true, channel: ch })}>编辑</button>
              </div>
              <div class="mt-3 flex gap-2 border-t border-[var(--color-line-soft)] pt-3">
                <button class="btn btn-ghost btn-xs flex-1" disabled={testing === ch.id} onclick={() => testChannel(ch)}>
                  <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M22 2 11 13M22 2 15 22l-4-9-9-4 20-7z"/></svg>
                  {testing === ch.id ? '发送中…' : '发送测试'}
                </button>
                <button class="btn btn-danger btn-xs" aria-label="删除渠道" onclick={() => (deleteTarget = ch)}>
                  <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14"/></svg>
                </button>
              </div>
            </div>
          {/each}
        </div>
      {/if}
      {#if hasTelegram}
        <div class="hairline px-5 py-3.5 text-xs leading-relaxed text-[var(--color-ink-faint)]">
          <span class="font-semibold text-[var(--color-ink-dim)]">提示：</span>
          Telegram bot 支持 <code class="num rounded bg-[var(--color-void)] px-1 py-0.5 text-[var(--color-amber)]">/tunnel</code> 命令，可生成临时访问链接以远程打开本控制台。
          {#if tunnel?.active && tunnel.url}
            <span class="ml-1">当前临时链接：<a class="num break-all text-[var(--color-info)] underline" href={tunnel.url} target="_blank" rel="noreferrer">{tunnel.url}</a></span>
          {/if}
        </div>
      {/if}
    </section>

    <!-- 事件规则 -->
    <section class="panel overflow-hidden">
      <div class="flex items-center gap-2 border-b border-[var(--color-line)] px-5 py-4">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-violet)" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 11l3 3 8-8M21 12v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h11"/></svg>
        <h3 class="text-sm font-bold">事件规则 · {schema.events.length}</h3>
      </div>
      <div class="p-4">
        <EventRulesEditor
          events={schema.events}
          rules={cfg.events}
          channels={cfg.channels}
          onchange={setEventRule}
        />
      </div>
    </section>
  </div>
{/if}

{#if schema}
  <ChannelForm
    open={chForm.open}
    channel={chForm.channel}
    kinds={schema.channel_kinds}
    existingIds={cfg ? cfg.channels.map((c) => c.id) : []}
    onclose={() => (chForm = { open: false, channel: null })}
    onsave={saveChannel}
  />
{/if}

<Modal open={!!deleteTarget} title="删除该渠道？" tone="danger" onclose={() => { if (!deleting) deleteTarget = null; }}>
  {#if deleteTarget}
    <p>将删除渠道 <strong class="text-[var(--color-danger)]">「{deleteTarget.id}」</strong>。该渠道在事件规则中的引用也会失效。</p>
    <p class="mt-2 text-xs text-[var(--color-ink-faint)]">删除将立即保存生效。</p>
  {/if}
  {#snippet footer()}
    <button class="btn btn-ghost" disabled={deleting} onclick={() => (deleteTarget = null)}>取消</button>
    <button class="btn btn-danger-solid" disabled={deleting} onclick={confirmDelete}>{deleting ? '删除中…' : '删除'}</button>
  {/snippet}
</Modal>
