<script lang="ts">
  import type { NotifyChannel, ChannelKindSchema } from '../lib/types';
  import { api, ApiError } from '../lib/api';
  import { toasts } from '../lib/events.svelte';
  import Modal from './Modal.svelte';
  import Field from './Field.svelte';
  import Toggle from './Toggle.svelte';

  interface Props {
    open: boolean;
    channel: NotifyChannel | null;
    kinds: ChannelKindSchema[];
    existingIds: string[];
    onclose: () => void;
    onsave: (ch: NotifyChannel) => void;
  }
  let { open, channel, kinds, existingIds, onclose, onsave }: Props = $props();

  const isEdit = $derived(!!channel);

  // list fields are stored as string[]; we render comma-separated text inputs for them
  const LIST_FIELDS = new Set(['chat_ids', 'to']);
  const NUMBER_FIELDS = new Set(['port']);
  const BOOL_FIELDS = new Set(['starttls']);

  const FIELD_LABELS: Record<string, string> = {
    token: 'Bot Token',
    chat_ids: 'Chat IDs（逗号分隔）',
    url: 'Webhook URL',
    base: 'Base（可选，留空用默认）',
    device_key: 'Device Key',
    server: '服务器（可选，留空用默认）',
    topic: 'Topic',
    host: 'SMTP 主机',
    port: '端口',
    username: '用户名',
    password: '密码',
    from: '发件人',
    to: '收件人（逗号分隔）',
    starttls: 'STARTTLS',
  };

  // one-line plain-language help under each field
  const FIELD_HINTS: Record<string, string> = {
    token: '机器人令牌（加密保存）。',
    chat_ids: '接收通知的会话；可用下方「配对」自动获取。',
    url: '接收 POST JSON 的地址。',
    base: 'Bark 服务器地址。',
    device_key: 'Bark 设备密钥。',
    server: 'ntfy 服务器地址。',
    topic: 'ntfy 主题。',
    host: '邮件服务器地址。',
    port: '邮件服务器端口。',
    username: '登录用户名。',
    password: '登录密码（加密保存）。',
    from: '发件地址。',
    to: '收件地址（逗号分隔）。',
    starttls: '是否使用 STARTTLS。',
  };

  // dynamic description for the channel kind <select>
  const KIND_DESC: Record<string, string> = {
    telegram: 'Telegram：用机器人 token + chat_ids 推送，可用「配对」自动获取 chat。',
    webhook: 'Webhook：向指定 URL POST 一段 JSON。',
    bark: 'Bark：iOS 推送，需服务器地址与设备密钥。',
    ntfy: 'ntfy：基于服务器+主题的推送，token 可选。',
    smtp: 'SMTP：通过邮件服务器发邮件，支持 STARTTLS。',
  };

  let id = $state('');
  let kind = $state('telegram');
  let enabled = $state(true);
  // working values keyed by field name; lists/numbers/bools stored as string/number/bool
  let values = $state<Record<string, unknown>>({});
  // optional telegram api_base (not part of kind schema fields)
  let apiBase = $state('');
  // which secret fields already have a stored value on the server (placeholder hint)
  let hasSecret = $state<Record<string, boolean>>({});
  let saving = $state(false);

  const kindSchema = $derived(kinds.find((k) => k.kind === kind));

  // ---- telegram pairing state ----
  let pairing = $state(false); // request in flight (start)
  let pairCode = $state<string | null>(null);
  let pairExpiresMin = $state(0);
  let pairSession = $state<string | null>(null);
  let pairPoll: ReturnType<typeof setInterval> | null = null;

  // pairing needs a saved channel whose token is already stored on the server
  const canPair = $derived(kind === 'telegram' && isEdit && hasSecret.token === true);

  function stopPair() {
    if (pairPoll) {
      clearInterval(pairPoll);
      pairPoll = null;
    }
    pairing = false;
    pairCode = null;
    pairSession = null;
  }

  async function startPair() {
    stopPair();
    pairing = true;
    try {
      const r = await api.pairStart();
      pairSession = r.session_id;
      pairCode = r.code;
      pairExpiresMin = Math.max(1, Math.round(r.expires_in / 60));
      pairPoll = setInterval(pollPair, 2000);
    } catch (e) {
      pairing = false;
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '发起配对失败');
    }
  }

  async function pollPair() {
    const sid = pairSession;
    if (!sid) return;
    try {
      const r = await api.pairStatus(sid);
      if (r.status === 'paired' && r.chat_id) {
        const cid = String(r.chat_id);
        const cur = String(values.chat_ids ?? '')
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean);
        if (!cur.includes(cid)) cur.push(cid);
        setVal('chat_ids', cur.join(', '));
        toasts.ok(`✅ 已获取 Chat ID: ${cid}`);
        stopPair();
      } else if (r.status === 'expired') {
        toasts.err('配对码已过期，请重试');
        stopPair();
      }
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '配对状态查询失败');
      stopPair();
    }
  }

  // stop polling whenever the form closes
  $effect(() => {
    if (!open) stopPair();
  });

  function listToText(v: unknown): string {
    return Array.isArray(v) ? v.join(', ') : '';
  }

  function hydrate() {
    id = channel?.id ?? '';
    kind = channel?.kind ?? kinds[0]?.kind ?? 'telegram';
    enabled = channel?.enabled ?? true;
    const s = (channel?.settings ?? {}) as Record<string, unknown>;
    const v: Record<string, unknown> = {};
    const hs: Record<string, boolean> = {};
    for (const k of kinds) {
      // discover has_<secret> markers from the redacted settings
      for (const secret of k.secrets) {
        if (s[`has_${secret}`] === true) hs[secret] = true;
      }
    }
    const ks = kinds.find((k) => k.kind === kind);
    if (ks) {
      for (const f of ks.fields) {
        if (ks.secrets.includes(f)) {
          v[f] = ''; // never prefill secrets
        } else if (LIST_FIELDS.has(f)) {
          v[f] = listToText(s[f]);
        } else if (NUMBER_FIELDS.has(f)) {
          v[f] = typeof s[f] === 'number' ? s[f] : '';
        } else if (BOOL_FIELDS.has(f)) {
          v[f] = s[f] === true;
        } else {
          v[f] = typeof s[f] === 'string' ? s[f] : '';
        }
      }
    }
    values = v;
    hasSecret = hs;
    apiBase = typeof s.api_base === 'string' ? s.api_base : '';
  }

  let lastId = $state<string | null>(null);
  $effect(() => {
    if (open && (channel?.id ?? '__new') !== lastId) {
      lastId = channel?.id ?? '__new';
      hydrate();
    }
    if (!open) lastId = null;
  });

  // when kind changes for a NEW channel, re-init the relevant field set
  function onKind(next: string) {
    kind = next;
    const ks = kinds.find((k) => k.kind === next);
    const v: Record<string, unknown> = {};
    if (ks) {
      for (const f of ks.fields) {
        if (ks.secrets.includes(f)) v[f] = '';
        else if (LIST_FIELDS.has(f)) v[f] = '';
        else if (NUMBER_FIELDS.has(f)) v[f] = f === 'port' ? 587 : '';
        else if (BOOL_FIELDS.has(f)) v[f] = f === 'starttls' ? true : false;
        else v[f] = '';
      }
    }
    values = v;
    apiBase = '';
    stopPair();
  }

  function setVal(f: string, val: unknown) {
    values = { ...values, [f]: val };
  }

  function buildSettings(): Record<string, unknown> {
    const ks = kindSchema;
    const out: Record<string, unknown> = {};
    if (!ks) return out;
    for (const f of ks.fields) {
      const raw = values[f];
      if (ks.secrets.includes(f)) {
        const text = String(raw ?? '').trim();
        if (text) out[f] = text; // only send plaintext when user typed something new
        continue;
      }
      if (LIST_FIELDS.has(f)) {
        out[f] = String(raw ?? '')
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean);
      } else if (NUMBER_FIELDS.has(f)) {
        const n = Number(raw);
        out[f] = Number.isFinite(n) ? n : 0;
      } else if (BOOL_FIELDS.has(f)) {
        out[f] = raw === true;
      } else {
        out[f] = String(raw ?? '').trim();
      }
    }
    // telegram-only optional custom API base
    if (ks.kind === 'telegram') {
      const ab = apiBase.trim();
      if (ab) out.api_base = ab;
    }
    return out;
  }

  function save() {
    const tid = id.trim();
    if (!tid) {
      toasts.err('请填写渠道 ID');
      return;
    }
    if (!isEdit && existingIds.includes(tid)) {
      toasts.err('渠道 ID 已存在');
      return;
    }
    saving = true;
    try {
      onsave({ id: tid, kind, enabled, settings: buildSettings() });
      onclose();
    } finally {
      saving = false;
    }
  }
</script>

<Modal {open} title={isEdit ? '编辑渠道' : '添加渠道'} {onclose}>
  <div class="space-y-4">
    <div class="grid grid-cols-2 gap-3">
      <Field label="渠道 ID" hint="唯一标识，例如 tg-main">
        <input class="field" bind:value={id} disabled={isEdit} placeholder="tg-main" />
      </Field>
      <Field label="类型 (kind)">
        <select class="field" value={kind} disabled={isEdit} onchange={(e) => onKind((e.currentTarget as HTMLSelectElement).value)}>
          {#each kinds as k (k.kind)}<option value={k.kind} title={KIND_DESC[k.kind]}>{k.label}</option>{/each}
        </select>
        {#if KIND_DESC[kind]}<p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">{KIND_DESC[kind]}</p>{/if}
      </Field>
    </div>

    {#if kindSchema}
      {#each kindSchema.fields as f (f)}
        {@const isSecret = kindSchema.secrets.includes(f)}
        {#if BOOL_FIELDS.has(f)}
          <div class="flex items-center justify-between gap-3 rounded-lg border border-[var(--color-line)] p-3.5">
            <div><span class="text-sm font-semibold">{FIELD_LABELS[f] ?? f}</span>{#if FIELD_HINTS[f]}<div class="text-[0.7rem] text-[var(--color-ink-faint)]">{FIELD_HINTS[f]}</div>{/if}</div>
            <Toggle checked={values[f] === true} onchange={(v) => setVal(f, v)} />
          </div>
        {:else if NUMBER_FIELDS.has(f)}
          <Field label={FIELD_LABELS[f] ?? f} hint={FIELD_HINTS[f]}>
            <input class="field" type="number" min="1" step="1" value={String(values[f] ?? '')} oninput={(e) => setVal(f, (e.currentTarget as HTMLInputElement).value)} placeholder="587" />
          </Field>
        {:else if isSecret}
          <Field label={FIELD_LABELS[f] ?? f} hint={hasSecret[f] ? '已设置，留空保持不变。' : FIELD_HINTS[f]}>
            <input
              class="field"
              type="password"
              value={String(values[f] ?? '')}
              oninput={(e) => setVal(f, (e.currentTarget as HTMLInputElement).value)}
              placeholder={hasSecret[f] ? '已设置（留空保持不变）' : ''}
            />
          </Field>
        {:else}
          <Field label={FIELD_LABELS[f] ?? f} hint={FIELD_HINTS[f]}>
            <input class="field" value={String(values[f] ?? '')} oninput={(e) => setVal(f, (e.currentTarget as HTMLInputElement).value)} />
          </Field>
        {/if}
      {/each}
    {/if}

    {#if kind === 'telegram'}
      <Field label="自定义 API 基址 api_base（可选）" hint="默认 api.telegram.org 不通时填自定义 Bot API 基址；留空走默认。">
        <input class="field" value={apiBase} oninput={(e) => (apiBase = (e.currentTarget as HTMLInputElement).value)} placeholder="https://api.telegram.org" />
      </Field>

      <div class="rounded-lg border border-[var(--color-line)] p-3.5">
        <div class="flex items-center justify-between gap-3">
          <div class="min-w-0">
            <div class="text-sm font-semibold">配对（自动获取 Chat ID）</div>
            <div class="text-xs text-[var(--color-ink-faint)]">无需手动填写 Chat ID，向 bot 发送验证码即可自动获取</div>
          </div>
          <button class="btn btn-ghost btn-xs shrink-0" disabled={!canPair || pairing} onclick={startPair}>
            {pairing ? '配对中…' : '配对获取 Chat ID'}
          </button>
        </div>

        {#if !canPair}
          <p class="mt-2 text-[0.7rem] text-[var(--color-warn)]">请先填 token 并保存渠道，再配对。</p>
        {/if}

        {#if pairCode}
          <div class="mt-3 hairline space-y-2 pt-3">
            <p class="text-xs text-[var(--color-ink-dim)]">
              在 Telegram 里给你的 bot 发送这串验证码（{pairExpiresMin} 分钟内有效）：
            </p>
            <div class="num select-all text-center text-2xl font-bold tracking-[0.35em] text-[var(--color-amber)]">{pairCode}</div>
            <div class="flex items-center justify-center gap-2 text-xs text-[var(--color-ink-faint)]">
              <svg class="animate-spin" viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M12 3a9 9 0 1 0 9 9"/></svg>
              等待配对…
            </div>
          </div>
        {/if}
      </div>
    {/if}

    <div class="flex items-center justify-between gap-3">
      <div><span class="lbl">启用</span><div class="text-[0.7rem] text-[var(--color-ink-faint)]">是否启用该渠道。</div></div>
      <Toggle checked={enabled} onchange={(v) => (enabled = v)} />
    </div>
  </div>
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={onclose} disabled={saving}>取消</button>
    <button class="btn btn-primary" onclick={save} disabled={saving}>保存</button>
  {/snippet}
</Modal>
