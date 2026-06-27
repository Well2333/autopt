<script lang="ts">
  import type { DownloaderCfg, DownloaderKind, ScopeMode } from '../lib/types';
  import { toasts } from '../lib/events.svelte';
  import { bytesToBigUnit, bigUnitToBytes, fmtBytes } from '../lib/format';
  import Modal from './Modal.svelte';
  import Field from './Field.svelte';
  import Toggle from './Toggle.svelte';

  interface Props {
    open: boolean;
    /** null = adding a new downloader */
    dl: DownloaderCfg | null;
    existingIds: string[];
    onclose: () => void;
    /** persisted callback returns success */
    onsave: (dl: DownloaderCfg) => Promise<boolean>;
    /** 接管该下载器全部现有种子（仅编辑已存在下载器时提供） */
    onadopt?: () => void;
  }
  let { open, dl, existingIds, onclose, onsave, onadopt }: Props = $props();

  const isEdit = $derived(!!dl);

  function blank(): DownloaderCfg {
    return {
      id: '',
      kind: 'qbittorrent',
      url: '',
      username: '',
      password: '',
      has_password: false,
      capacity_cap: null,
      save_path: null,
      category: null,
      management_scope: { mode: 'by_tag' },
      weight: 1,
      reserve_bytes: 10 * 1024 ** 3,
      buffer_bytes: 0,
      upload_mbps: null,
      burst_headroom_bytes: 0,
      reclaim_strategy: 'passive',
      paused_on_add: true,
      enabled: true,
    };
  }

  let d = $state<DownloaderCfg>(blank());
  let password = $state('');
  let capValue = $state<number | null>(null);
  let capUnit = $state<'GiB' | 'TiB'>('GiB');
  let saving = $state(false);

  let lastId = $state<string | null>(null);
  $effect(() => {
    const key = dl?.id ?? '__new';
    if (open && key !== lastId) {
      lastId = key;
      d = dl ? (structuredClone($state.snapshot(dl)) as DownloaderCfg) : blank();
      password = '';
      const cap = bytesToBigUnit(d.capacity_cap);
      capValue = cap.value;
      capUnit = cap.unit;
    }
    if (!open) lastId = null;
  });

  const SCOPE_OPTS: { v: ScopeMode; l: string }[] = [
    { v: 'by_tag', l: '按标签（推荐）' },
    { v: 'by_path', l: '按路径' },
    { v: 'by_tag_and_path', l: '标签+路径' },
    { v: 'off', l: '关闭（危险）' },
  ];
  const SCOPE_DESC: Record<ScopeMode, string> = {
    by_tag: '只管由 autopt 打标签的种子，与手动种子隔离，最安全。',
    by_path: '只管保存路径在指定前缀下的种子。',
    by_tag_and_path: '标签与路径都满足才纳管，更严格。',
    off: '管理下载器里所有种子（含手动添加的！）仅在专用下载器使用。',
  };

  const scopePrefixes = $derived((d.management_scope.prefixes ?? []).join('\n'));
  function setScopeMode(mode: ScopeMode) {
    d = { ...d, management_scope: { ...d.management_scope, mode } };
  }
  function setScopePrefixes(text: string) {
    const prefixes = text.split('\n').map((s) => s.trim()).filter(Boolean);
    d = { ...d, management_scope: { ...d.management_scope, prefixes } };
  }

  function gibInput(bytes: number): number {
    return +(bytes / 1024 ** 3).toFixed(2);
  }
  function setGib(k: 'reserve_bytes' | 'buffer_bytes' | 'burst_headroom_bytes', gib: number) {
    d = { ...d, [k]: Math.round((isNaN(gib) ? 0 : gib) * 1024 ** 3) };
  }
  function applyCap() {
    d = { ...d, capacity_cap: bigUnitToBytes(capValue, capUnit) };
  }

  async function save() {
    const id = d.id.trim();
    const url = d.url.trim();
    if (!id || !url) {
      toasts.err('请填写标识与地址');
      return;
    }
    if (!isEdit && existingIds.includes(id)) {
      toasts.err('该账号下已有同名下载器');
      return;
    }
    saving = true;
    const out: DownloaderCfg = {
      ...$state.snapshot(d),
      id,
      url,
      username: d.username.trim(),
      save_path: d.save_path?.trim() ? d.save_path.trim() : null,
      category: d.category?.trim() ? d.category.trim() : null,
    };
    // only send plaintext password when freshly entered
    const pw = password.trim();
    if (pw) out.password = pw;
    else delete out.password;
    try {
      const ok = await onsave(out);
      if (ok) onclose();
    } finally {
      saving = false;
    }
  }
</script>

<Modal {open} title={isEdit ? '编辑下载器' : '添加下载器'} tone="warn" size="lg" {onclose}>
  <div class="space-y-4">
    <!-- PROMINENT same-IP warning -->
    <div class="rounded-lg border px-3.5 py-3 text-[0.78rem] leading-relaxed" style="border-color:rgba(240,86,106,0.45);background:rgba(240,86,106,0.08);color:var(--color-danger);">
      ⚠ 切勿让同一站点的多个账号使用同一公网 IP 的下载器（含同机不同端口/容器），多账号同 IP 是封号高危行为。
    </div>

    <div class="grid grid-cols-2 gap-3">
      <Field label="标识 (id)" hint="该账号下唯一。">
        <input class="field" value={d.id} disabled={isEdit} oninput={(e) => (d = { ...d, id: (e.currentTarget as HTMLInputElement).value })} placeholder="qbit" />
      </Field>
      <Field label="类型 (kind)">
        <select class="field" value={d.kind} onchange={(e) => (d = { ...d, kind: (e.currentTarget as HTMLSelectElement).value as DownloaderKind })}>
          <option value="qbittorrent">qBittorrent</option>
          <option value="transmission">Transmission</option>
        </select>
      </Field>
    </div>

    <Field label="地址 (url)" hint="Web 面板 / RPC 地址，如 https://host:port/。">
      <input class="field" value={d.url} oninput={(e) => (d = { ...d, url: (e.currentTarget as HTMLInputElement).value })} placeholder="https://host:port/" />
    </Field>

    <div class="grid grid-cols-2 gap-3">
      <Field label="用户名"><input class="field" value={d.username} oninput={(e) => (d = { ...d, username: (e.currentTarget as HTMLInputElement).value })} placeholder="admin" /></Field>
      <Field label="密码" hint={isEdit && d.has_password ? '已设置，留空保持不变。' : '密码加密保存。'}>
        <input class="field" type="password" bind:value={password} placeholder={isEdit && d.has_password ? '••••••••（留空不变）' : ''} />
      </Field>
    </div>

    <!-- capacity & buffers -->
    <div class="hairline grid gap-3 pt-4 sm:grid-cols-3">
      <Field label="容量上限 capacity_cap" hint={d.capacity_cap == null ? '最多占用空间；留空=不限。' : `当前 ${fmtBytes(d.capacity_cap)}`}>
        <div class="flex gap-2">
          <input class="field" type="number" min="0" step="0.1" placeholder="无限制" bind:value={capValue} oninput={applyCap} />
          <select class="field !w-20" bind:value={capUnit} onchange={applyCap}>
            <option value="GiB">GiB</option>
            <option value="TiB">TiB</option>
          </select>
        </div>
      </Field>
      <Field label="预留空间 reserve (GiB)" hint={`预留底线：主动回收维持它，被动回收据它判断是否需腾位。当前 ${fmtBytes(d.reserve_bytes)}`}>
        <input class="field" type="number" min="0" step="1" value={gibInput(d.reserve_bytes)} oninput={(e) => setGib('reserve_bytes', +(e.currentTarget as HTMLInputElement).value)} />
      </Field>
      <Field label="缓冲空间 buffer (GiB)" hint={`主动回收时多删到 reserve+buffer，留更多余量；0=只删到 reserve。当前 ${fmtBytes(d.buffer_bytes)}`}>
        <input class="field" type="number" min="0" step="1" value={gibInput(d.buffer_bytes)} oninput={(e) => setGib('buffer_bytes', +(e.currentTarget as HTMLInputElement).value)} />
      </Field>
    </div>

    <!-- 带宽 + 突发预留 -->
    <div class="grid gap-3 sm:grid-cols-2">
      <Field label="上传带宽 upload (Mbps)" hint="该下载器所在主机的上传带宽，养号偏好向导据此推荐每轮加种数/体积上限。">
        <input class="field" type="number" min="0" step="10" placeholder="如 100" value={d.upload_mbps ?? ''} oninput={(e) => (d = { ...d, upload_mbps: (e.currentTarget as HTMLInputElement).value === '' ? null : +(e.currentTarget as HTMLInputElement).value })} />
      </Field>
      <Field label="突发预留 burst headroom (GiB)" hint={`常规加种留出的冗余空间：旧种未达 H&R 无法回收、常规空间满时，每轮最优的高价值新种仍可落入此预留，避免错过好种。0=不预留。当前 ${fmtBytes(d.burst_headroom_bytes)}`}>
        <input class="field" type="number" min="0" step="1" value={gibInput(d.burst_headroom_bytes)} oninput={(e) => setGib('burst_headroom_bytes', +(e.currentTarget as HTMLInputElement).value)} />
      </Field>
    </div>

    <div class="grid gap-3 sm:grid-cols-3">
      <Field label="权重 weight" hint="多下载器分配候选种子的相对权重。">
        <input class="field" type="number" min="0" step="0.1" value={d.weight} oninput={(e) => (d = { ...d, weight: +(e.currentTarget as HTMLInputElement).value })} />
      </Field>
      <Field label="保存路径 save_path" hint="加种目录；留空=下载器默认。">
        <input class="field" value={d.save_path ?? ''} oninput={(e) => (d = { ...d, save_path: (e.currentTarget as HTMLInputElement).value || null })} placeholder="（默认）" />
      </Field>
      <Field label="分类 category" hint="加种时的下载器分类；留空=不设。">
        <input class="field" value={d.category ?? ''} oninput={(e) => (d = { ...d, category: (e.currentTarget as HTMLInputElement).value || null })} placeholder="（无）" />
      </Field>
    </div>

    <!-- management scope -->
    <div class="hairline grid gap-3 pt-4 sm:grid-cols-2">
      <Field label="管理范围 management_scope" warn={d.management_scope.mode === 'off' ? '已关闭：可能管理下载器内所有种子。' : null}>
        <select class="field" value={d.management_scope.mode} onchange={(e) => setScopeMode((e.currentTarget as HTMLSelectElement).value as ScopeMode)}>
          {#each SCOPE_OPTS as o (o.v)}<option value={o.v}>{o.l}</option>{/each}
        </select>
        <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">{SCOPE_DESC[d.management_scope.mode]}</p>
      </Field>
      {#if d.management_scope.mode === 'by_path' || d.management_scope.mode === 'by_tag_and_path'}
        <Field label="路径前缀（每行一个）">
          <textarea class="field" rows="3" value={scopePrefixes} oninput={(e) => setScopePrefixes((e.currentTarget as HTMLTextAreaElement).value)} placeholder="/downloads/autopt"></textarea>
        </Field>
      {/if}
    </div>

    <!-- 回收策略：两种独立的回收 -->
    <div class="hairline space-y-3 pt-4">
      <div class="lbl">回收策略<span class="ml-1.5 text-[0.7rem] font-normal text-[var(--color-ink-faint)]">始终启用其一</span></div>
      <div class="inline-flex rounded-lg border border-[var(--color-line)] bg-[var(--color-surface)] p-0.5 text-xs">
        <button class="rounded-md px-3 py-1 font-semibold transition-colors"
          style={d.reclaim_strategy === 'passive' ? 'background:var(--color-amber);color:#1a1206;' : 'color:var(--color-ink-dim);'}
          onclick={() => (d = { ...d, reclaim_strategy: 'passive' })}>仅被动</button>
        <button class="rounded-md px-3 py-1 font-semibold transition-colors"
          style={d.reclaim_strategy === 'active' ? 'background:var(--color-amber);color:#1a1206;' : 'color:var(--color-ink-dim);'}
          onclick={() => (d = { ...d, reclaim_strategy: 'active' })}>主动（含被动）</button>
      </div>
      <p class="text-[0.78rem] leading-relaxed text-[var(--color-ink-dim)]">
        {#if d.reclaim_strategy === 'passive'}
          <b>仅被动</b>：只在加种时空间不足，才删「单位空间收益更低」的旧种给更优新种腾位（以旧换新，仅当新种严格更优才换）。不下新种就不触发。
        {:else}
          <b>主动（含被动）</b>：在被动以旧换新之外，还按回收计划<b>定时巡检</b>，剩余空间低于预留线（reserve）即删低效种维持 headroom。
        {/if}
      </p>
      <p class="text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">挑哪些种子按账号的「驱逐策略」。是否实际删除由运行模式决定——启用即实际运行；预演请用账号级的「模拟运行测试」。</p>

      <div class="flex items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
        <div><div class="text-sm font-semibold">添加后暂停 paused_on_add</div><div class="text-xs text-[var(--color-ink-faint)]">加种后先暂停，不立即开始下载。</div></div>
        <Toggle checked={d.paused_on_add} onchange={(v) => (d = { ...d, paused_on_add: v })} />
      </div>

      {#if isEdit && onadopt}
        <div class="hairline pt-3">
          <button class="btn btn-ghost btn-xs w-full" onclick={() => onadopt?.()}>接管该下载器内全部现有种子</button>
          <p class="mt-1 text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">给下载器内尚无 autopt 标签的种子打标签纳管（仅打标签，不修改/删除文件）。</p>
        </div>
      {/if}
    </div>
  </div>

  {#snippet footer()}
    <button class="btn btn-ghost" onclick={onclose} disabled={saving}>取消</button>
    <button class="btn btn-primary" onclick={save} disabled={saving}>{saving ? '保存中…' : '保存'}</button>
  {/snippet}
</Modal>
