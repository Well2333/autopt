<script lang="ts">
  import type { DownloaderCfg, DownloaderKind, ScopeMode, DownloaderPreference, Accepts, FileOptimize } from '../lib/types';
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
      extra_buffer_bytes: 0,
      reclaim_strategy: 'passive',
      preference: 'balanced',
      accepts: 'both',
      paused_on_add: true,
      force_seed_top_n: 0,
      force_seed_upload_limit_bps: 0,
      file_optimize: 'reorder',
      prune_out_of_slot_regulars: true,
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
  function setGib(k: 'extra_buffer_bytes', gib: number) {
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
      <Field label="标识 (id)" hint="本下载器的名称，同账号内不可重复；用于日志与分配中区分多个下载器。例：qbit-main。创建后不可改。">
        <input class="field" value={d.id} disabled={isEdit} oninput={(e) => (d = { ...d, id: (e.currentTarget as HTMLInputElement).value })} placeholder="qbit" />
      </Field>
      <Field label="类型 (kind)">
        <select class="field" value={d.kind} onchange={(e) => (d = { ...d, kind: (e.currentTarget as HTMLSelectElement).value as DownloaderKind })}>
          <option value="qbittorrent">qBittorrent</option>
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

    <!-- 容量上限 + 额外缓存容量 -->
    <div class="hairline grid gap-3 pt-4 sm:grid-cols-2">
      <Field label="容量上限 capacity_cap" hint={d.capacity_cap == null ? 'autopt 托管种子的目标占用上限；留空=不限。' : `当前 ${fmtBytes(d.capacity_cap)}`}>
        <div class="flex gap-2">
          <input class="field" type="number" min="0" step="0.1" placeholder="无限制" bind:value={capValue} oninput={applyCap} />
          <select class="field !w-20" bind:value={capUnit} onchange={applyCap}>
            <option value="GiB">GiB</option>
            <option value="TiB">TiB</option>
          </select>
        </div>
      </Field>
      <Field label="额外缓存容量 extra buffer (GiB)" hint={`仅当容量已满、且旧种都未达 H&R 无法回收时，允许临时超出上限收种；且**只有上传潜力非常高**（又热、又大、最好 2xfree）的种子才配借用，普通种宁可不收。之后回收会把托管总量压回上限内。0=不允许超额。当前 ${fmtBytes(d.extra_buffer_bytes)}`}>
        <input class="field" type="number" min="0" step="1" value={gibInput(d.extra_buffer_bytes)} oninput={(e) => setGib('extra_buffer_bytes', +(e.currentTarget as HTMLInputElement).value)} />
      </Field>
    </div>

    <p class="text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">
      💡 上传/下载带宽<b>自动读取下载器的全局限速</b>（无需手填）：下载限速用于估算 free 时间内能否下完、
      跳过来不及下完的种子；上传限速用于判断上传链路是否跑满。若下载器未设全局限速，则相关门控不生效——
      建议在下载器里设好全局限速以获得最佳调度。
    </p>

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

    <!-- 路由偏好 + 收种硬过滤：两个独立维度 -->
    <div class="hairline space-y-4 pt-4">
      <!-- 路由偏好 preference：仅多下载器时影响新种优先分给谁，不拒收 -->
      <div class="space-y-2">
        <div class="lbl">路由偏好 preference<span class="ml-1.5 text-[0.7rem] font-normal text-[var(--color-ink-faint)]">仅多下载器时影响新种优先分给谁</span></div>
        <select class="field" value={d.preference}
          onchange={(e) => (d = { ...d, preference: (e.currentTarget as HTMLSelectElement).value as DownloaderPreference })}>
          <option value="balanced">均衡（默认）</option>
          <option value="prefer_upload">偏好上行</option>
          <option value="prefer_bonus">偏好魔力</option>
        </select>
        <p class="text-[0.78rem] leading-relaxed text-[var(--color-ink-dim)]">
          {#if d.preference === 'balanced'}
            <b>均衡</b>：不偏向任何一类，按权重正常分配（推荐）。
          {:else if d.preference === 'prefer_upload'}
            <b>偏好上行</b>：有多台下载器时优先把<b>刷上行种</b>路由到这台。适合<b>带宽高</b>的机器。仅影响路由，不拒收魔力种。
          {:else}
            <b>偏好魔力</b>：有多台下载器时优先把<b>刷魔力种</b>路由到这台。适合<b>容量大、带宽低</b>的机器。仅影响路由，不拒收上行种。
          {/if}
        </p>
      </div>

      <!-- 收种 accepts：硬过滤，拒收另一类新种 -->
      <div class="space-y-2">
        <div class="lbl">收种 accepts<span class="ml-1.5 text-[0.7rem] font-normal text-[var(--color-ink-faint)]">该下载器接受哪类新种（硬过滤）</span></div>
        <select class="field" value={d.accepts}
          onchange={(e) => (d = { ...d, accepts: (e.currentTarget as HTMLSelectElement).value as Accepts })}>
          <option value="both">两类都收（默认）</option>
          <option value="upload_only">仅上行</option>
          <option value="bonus_only">仅魔力</option>
        </select>
        <p class="text-[0.78rem] leading-relaxed text-[var(--color-ink-dim)]">
          {#if d.accepts === 'both'}
            <b>两类都收</b>：刷上行、刷魔力两类新种都接受（推荐）。
          {:else if d.accepts === 'upload_only'}
            <b>仅上行</b>：只收刷上行种，<b>硬拒收刷魔力种</b>。适合带宽高、专做上行的机器。
          {:else}
            <b>仅魔力</b>：只收刷魔力种，<b>硬拒收刷上行种</b>。适合容量大、带宽低、专屯大魔力种的机器。
          {/if}
        </p>
      </div>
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
          <b>主动（含被动）</b>：在被动以旧换新之外，还按回收计划<b>定时巡检</b>，只要托管总量超出容量上限（如借用过额外缓存后），就删低价值旧种，把总量压回上限以内。
        {/if}
      </p>
      <p class="text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">删谁=按种子当前「上行价值 / 魔力价值」双维度自动选最低者（无需配置）；想保留特定种子用账号·高级·「回收」规则。是否实际删除由运行模式决定——启用即实际运行，预演用账号级「模拟运行测试」。</p>

      <div class="rounded-lg border border-[var(--color-line)] p-3.5">
        <div class="flex items-center justify-between gap-3">
          <div class="pr-3">
            <div class="text-sm font-semibold">清理槽外僵尸种 prune_out_of_slot_regulars</div>
            <div class="text-xs leading-relaxed text-[var(--color-ink-faint)]">
              回收时（含被动、不依赖容量压力）自动清理「排在非官方魔力前 50 名之外且长期零上传」的僵尸种；
              在传 / 官方 / 3 天内新囤 / 受保留 / 未满 H&R 的一律保住。默认开。
            </div>
          </div>
          <Toggle checked={d.prune_out_of_slot_regulars} onchange={(v) => (d = { ...d, prune_out_of_slot_regulars: v })} />
        </div>
      </div>

      <div class="flex items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
        <div><div class="text-sm font-semibold">添加后暂停 paused_on_add</div><div class="text-xs text-[var(--color-ink-faint)]">加种后先暂停，不立即开始下载。</div></div>
        <Toggle checked={d.paused_on_add} onchange={(v) => (d = { ...d, paused_on_add: v })} />
      </div>

      <div class="rounded-lg border border-[var(--color-line)] p-3.5">
        <div class="mb-2 flex items-center justify-between gap-3">
          <div class="text-sm font-semibold">按文件可用性优化下载 file_optimize</div>
          <select class="field !w-56" value={d.file_optimize ?? 'reorder'} onchange={(e) => (d = { ...d, file_optimize: (e.currentTarget as HTMLSelectElement).value as FileOptimize })}>
            <option value="off">关闭</option>
            <option value="reorder">重排（默认）</option>
            <option value="reorder_and_deselect" disabled={d.accepts === 'bonus_only'}>重排 + 关高可用文件{d.accepts === 'bonus_only' ? '（仅魔力下载器不可用）' : ''}</option>
          </select>
        </div>
        <div class="text-xs leading-snug text-[var(--color-ink-faint)]">
          <b>重排</b>：所有种按 rarest-first 优先下低可用性文件（加速冷门大种完成），绝不关文件——对魔力种安全，H&R 站也安全。<br />
          <b>重排 + 关高可用文件</b>：额外对「刷上行且下满后也无魔力前途」的种关掉高可用文件、只下稀缺子集抢上传（可小盘刷超容量大包）。<b>仅无 H&R 站生效</b>；「是否有魔力前途」由账号级 50 魔力槽自动判定（非写死体积）。<b>均仅 qBittorrent。</b><br />
          <b>「仅魔力」收种的下载器不可开启关文件</b>：魔力种要求全部下完，关文件会使其永不 100% 完整、恒产 0 魔力。
        </div>
        {#if d.accepts === 'bonus_only' && d.file_optimize === 'reorder_and_deselect'}
          <div class="mt-2 rounded-md px-2.5 py-1.5 text-[0.72rem]" style="background:rgba(240,86,106,0.08);color:var(--color-danger);">⚠ 该下载器为「仅魔力」，关文件模式不会对其生效，请改回「重排」。</div>
        {/if}
      </div>
    </div>

    <!-- 魔力保活：强制做种 -->
    <div class="hairline space-y-3 pt-4">
      <div class="lbl">魔力保活（强制做种）</div>
      <p class="text-[0.78rem] leading-relaxed text-[var(--color-ink-dim)]">
        高魔力但低上传的种子常被下载器排进队列而停做种、丢魔力。开启后，autopt 会把魔力最高的 <b>N 个低上传在管种</b>设为「强制继续」（绕过队列），让它们持续做种产魔力。
      </p>
      <div class="grid gap-3 sm:grid-cols-2">
        <Field label="强制做种数量 N" hint="0=关闭。设为魔力最高的 N 个低上传种强制做种。">
          <input class="field" type="number" min="0" max="100" step="1" value={d.force_seed_top_n ?? 0} oninput={(e) => (d = { ...d, force_seed_top_n: +(e.currentTarget as HTMLInputElement).value })} />
        </Field>
        <Field label="单种上传限速 (KiB/s)" hint="限制每个强制做种种的上传带宽占用，0=不限。（qBit 无每种连接数限制，故用限速+数量 N 控制资源占用。）">
          <input class="field" type="number" min="0" step="64" value={Math.round((d.force_seed_upload_limit_bps ?? 0) / 1024)} oninput={(e) => (d = { ...d, force_seed_upload_limit_bps: Math.max(0, Math.round(+(e.currentTarget as HTMLInputElement).value)) * 1024 })} />
        </Field>
      </div>
      {#if (d.force_seed_top_n ?? 0) > 0}
        <p class="text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">仅作用于<b>已完成</b>的 autopt 托管做种；不会启动任何下载，也不与分享率保护冲突。掉出前 N 名的种子会自动取消强制。</p>
      {/if}
    </div>

    {#if isEdit && onadopt}
      <div class="hairline pt-4">
        <button class="btn btn-ghost btn-xs w-full" onclick={() => onadopt?.()}>接管该下载器内全部现有种子</button>
        <p class="mt-1 text-[0.7rem] leading-snug text-[var(--color-warn)]">⚠ 给下载器内尚无 autopt 标签的现有种子补打标签，纳入 autopt 托管。接管动作本身只加标签、不动文件；但<b>纳管后这些种子会计入容量、并和其他托管种子一样可能被回收策略删除（含文件）</b>。请只对希望交给 autopt 管理的种子使用。</p>
      </div>
    {/if}
  </div>

  {#snippet footer()}
    <button class="btn btn-ghost" onclick={onclose} disabled={saving}>取消</button>
    <button class="btn btn-primary" onclick={save} disabled={saving}>{saving ? '保存中…' : '保存'}</button>
  {/snippet}
</Modal>
