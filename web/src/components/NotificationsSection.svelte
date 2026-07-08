<script lang="ts">
  import type { NotifyConfig, NotifySchema, NotifyChannel, NotifyEventRule, NetworkScopes } from '../lib/types';
  import { api, ApiError } from '../lib/api';
  import { toasts } from '../lib/events.svelte';
  import Badge from './Badge.svelte';
  import Toggle from './Toggle.svelte';
  import EmptyState from './EmptyState.svelte';
  import ChannelForm from './ChannelForm.svelte';
  import EventRulesEditor from './EventRulesEditor.svelte';
  import Modal from './Modal.svelte';

  interface Props {
    notifications: NotifyConfig;
    schema: NotifySchema | null;
    /** mutate config + debounced save (toggles / events / summary) */
    onchange: (n: NotifyConfig) => void;
    /** structural change (channels) — persist immediately, returns success */
    onsavenow: () => Promise<boolean>;
    /** 代理生效范围：渠道类代理开关就近放在各渠道卡片上（数据仍存全局 network.scopes）。 */
    scopes: NetworkScopes;
    /** 是否已配置全局代理 proxy_url（未配置时渠道代理开关无意义、禁用）。 */
    hasProxy: boolean;
    /** 切换某渠道类型是否走代理。 */
    onscope: (kind: keyof NetworkScopes, on: boolean) => void;
  }
  let { notifications, schema, onchange, onsavenow, scopes, hasProxy, onscope }: Props = $props();

  // 渠道类型 → network.scopes 键（一一对应）；SMTP 暂不支持代理（lettre 限制）。
  const PROXY_KINDS: readonly (keyof NetworkScopes)[] = ['telegram', 'webhook', 'bark', 'ntfy', 'smtp'];
  const isProxyKind = (k: string): k is keyof NetworkScopes => (PROXY_KINDS as readonly string[]).includes(k);

  let chForm = $state<{ open: boolean; channel: NotifyChannel | null }>({ open: false, channel: null });
  let deleteTarget = $state<NotifyChannel | null>(null);
  let testing = $state<string | null>(null);
  let deleting = $state(false);

  // telegram tunnel status (informational)
  let tunnel = $state<{ active: boolean; url?: string; expires_at?: number } | null>(null);
  const hasTelegram = $derived(notifications.channels.some((c) => c.kind === 'telegram'));
  $effect(() => {
    api.tunnel().then((t) => (tunnel = t)).catch(() => (tunnel = null));
  });

  function kindLabel(kind: string): string {
    return schema?.channel_kinds.find((k) => k.kind === kind)?.label ?? kind;
  }

  function channelSummary(ch: NotifyChannel): string {
    const s = ch.settings;
    const parts: string[] = [];
    const push = (label: string, v: unknown) => {
      if (v == null || v === '' || (Array.isArray(v) && v.length === 0)) return;
      parts.push(`${label}: ${Array.isArray(v) ? v.join(',') : v}`);
    };
    switch (ch.kind) {
      case 'telegram': push('chat', s.chat_ids); if (s.has_token) parts.push('token: ✓'); break;
      case 'webhook': push('url', s.url); break;
      case 'bark': push('key', s.device_key); if (s.base) push('base', s.base); break;
      case 'ntfy': push('topic', s.topic); if (s.server) push('server', s.server); if (s.has_token) parts.push('token: ✓'); break;
      case 'smtp': push('host', s.host); push('port', s.port); push('to', s.to); break;
    }
    return parts.join(' · ');
  }

  // ---- channels (immediate persistence) ----
  async function saveChannel(ch: NotifyChannel) {
    const idx = notifications.channels.findIndex((c) => c.id === ch.id);
    const channels = [...notifications.channels];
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
    onchange({ ...notifications, channels });
    const ok = await onsavenow();
    if (ok) toasts.ok(idx >= 0 ? '渠道已更新' : '渠道已添加');
  }

  async function confirmDelete() {
    if (!deleteTarget) return;
    deleting = true;
    onchange({ ...notifications, channels: notifications.channels.filter((c) => c.id !== deleteTarget!.id) });
    deleteTarget = null;
    const ok = await onsavenow();
    if (ok) toasts.ok('渠道已删除');
    deleting = false;
  }

  async function testChannel(ch: NotifyChannel) {
    testing = ch.id;
    try {
      await api.testChannel(ch.id);
      toasts.ok(`已通过「${ch.id}」发送测试消息`);
    } catch (e) {
      toasts.err(e instanceof ApiError ? e.body || e.message : '测试发送失败');
    } finally {
      testing = null;
    }
  }

  function setEventRule(eventId: string, rule: NotifyEventRule) {
    onchange({ ...notifications, events: { ...notifications.events, [eventId]: rule } });
  }
  function setEnabled(v: boolean) {
    onchange({ ...notifications, enabled: v });
  }
  // 清空各事件的显式配置 → 全部回退到注册表默认（开关 + 级别）。
  let resetting = $state(false);
  async function resetEventsToDefault() {
    onchange({ ...notifications, events: {} });
    resetting = true;
    const ok = await onsavenow();
    resetting = false;
    if (ok) toasts.ok('通知事件已重置为默认（开关与级别）');
  }
</script>

<div class="space-y-5">
  <!-- 全局开关 + 摘要间隔 -->
  <section class="panel overflow-hidden">
    <div class="flex items-center gap-2 border-b border-[var(--color-line)] px-5 py-4">
      <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-amber)" stroke-width="2" stroke-linecap="round"><path d="M12 2a6 6 0 0 0-6 6c0 4-1.5 5.5-2.5 6.5C3 15 3 16 4 16h16c1 0 1-1 .5-1.5C19.5 13.5 18 12 18 8a6 6 0 0 0-6-6z"/></svg>
      <h3 class="text-sm font-bold">通知</h3>
    </div>
    <div class="space-y-4 p-5">
      <div class="flex items-center justify-between rounded-lg border p-3.5" style="border-color:{notifications.enabled ? 'rgba(52,211,181,0.35)' : 'var(--color-line)'};background:{notifications.enabled ? 'rgba(52,211,181,0.05)' : 'transparent'};">
        <div><div class="text-sm font-semibold">启用通知 (enabled)</div><div class="text-xs text-[var(--color-ink-faint)]">总开关，关闭后所有渠道与事件均不推送。各类事件在下方「事件规则」里单独开关；「定期摘要」也在那里开关并设推送计划。</div></div>
        <Toggle checked={notifications.enabled} onchange={setEnabled} label={notifications.enabled ? '已启用' : '已停用'} />
      </div>
    </div>
  </section>

  <!-- 渠道 -->
  <section class="panel overflow-hidden">
    <div class="flex items-center justify-between border-b border-[var(--color-line)] px-5 py-4">
      <div class="flex items-center gap-2">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-info)" stroke-width="2" stroke-linecap="round"><path d="M4 4h16v12H5.2L4 17.2V4z"/></svg>
        <h3 class="text-sm font-bold">渠道 · {notifications.channels.length}</h3>
      </div>
      <button class="btn btn-primary btn-xs" onclick={() => (chForm = { open: true, channel: null })}>+ 添加渠道</button>
    </div>
    {#if notifications.channels.length === 0}
      <div class="p-5"><EmptyState title="尚未配置渠道" hint="添加 Telegram、Webhook、Bark、ntfy 或邮件渠道。" /></div>
    {:else}
      <div class="grid gap-3 p-4 lg:grid-cols-2">
        {#each notifications.channels as ch (ch.id)}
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
            {#if isProxyKind(ch.kind)}
              <div class="mt-3 flex items-center justify-between gap-2 border-t border-[var(--color-line-soft)] pt-3">
                <div class="flex items-center gap-2">
                  <span class="text-xs font-semibold text-[var(--color-ink-dim)]">走代理</span>
                  {#if ch.kind === 'smtp'}<span class="text-[0.68rem] text-[var(--color-ink-faint)]">（SMTP 暂不支持）</span>
                  {:else if !hasProxy}<span class="text-[0.68rem] text-[var(--color-ink-faint)]">（未配置代理）</span>{/if}
                </div>
                <Toggle
                  checked={scopes[ch.kind as keyof NetworkScopes] === true}
                  disabled={ch.kind === 'smtp' || !hasProxy}
                  onchange={(v) => onscope(ch.kind as keyof NetworkScopes, v)}
                />
              </div>
            {/if}
            <div class="mt-3 flex gap-2 border-t border-[var(--color-line-soft)] pt-3">
              <button class="btn btn-ghost btn-xs flex-1" disabled={testing === ch.id} onclick={() => testChannel(ch)}>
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
  {#if schema}
    <section class="panel overflow-hidden">
      <div class="flex items-center justify-between border-b border-[var(--color-line)] px-5 py-4">
        <div class="flex items-center gap-2">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-violet)" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 11l3 3 8-8M21 12v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2h11"/></svg>
          <h3 class="text-sm font-bold">事件规则 · {schema.events.length}</h3>
        </div>
        <button class="btn btn-ghost btn-xs" disabled={resetting} onclick={resetEventsToDefault} title="把所有事件的开关与级别恢复为系统默认">
          {resetting ? '重置中…' : '↺ 重置为默认'}
        </button>
      </div>
      <div class="p-4">
        <EventRulesEditor
          events={schema.events}
          rules={notifications.events}
          channels={notifications.channels}
          onchange={setEventRule}
          summaryCron={notifications.summary_cron}
          onSummaryCron={(cron) => onchange({ ...notifications, summary_cron: cron })}
        />
      </div>
    </section>
  {/if}
</div>

{#if schema}
  <ChannelForm
    open={chForm.open}
    channel={chForm.channel}
    kinds={schema.channel_kinds}
    existingIds={notifications.channels.map((c) => c.id)}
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
