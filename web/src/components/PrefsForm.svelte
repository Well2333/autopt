<script lang="ts">
  import type { Prefs, ScopeMode } from '../lib/types';
  import { api } from '../lib/api';
  import { fmtBytes, bytesToBigUnit, bigUnitToBytes } from '../lib/format';
  import { AutoSaver } from '../lib/autosave.svelte';
  import Field from './Field.svelte';
  import Toggle from './Toggle.svelte';
  import Modal from './Modal.svelte';
  import SaveStatus from './SaveStatus.svelte';

  interface Props { initial: Prefs; onsaved: (p: Prefs) => void; }
  let { initial, onsaved }: Props = $props();

  // local working copy
  function cloneInitial(): Prefs {
    return structuredClone($state.snapshot(initial)) as Prefs;
  }
  function initialSig(): string {
    return JSON.stringify($state.snapshot(initial));
  }
  let p = $state<Prefs>(cloneInitial());

  // reset working copy if a fresh initial arrives (after reload)
  let baseline = $state(initialSig());
  $effect(() => {
    const sig = JSON.stringify(initial);
    if (sig !== baseline) {
      baseline = sig;
      p = structuredClone($state.snapshot(initial)) as Prefs;
    }
  });

  // debounced auto-save
  const saver = new AutoSaver<Prefs>(async (snap) => {
    await api.savePrefs(snap);
    baseline = JSON.stringify(snap);
    onsaved(snap);
  });
  $effect(() => () => saver.dispose());

  // confirm modal for switching reclaim_mode -> live
  let liveConfirm = $state(false);
  // confirm modal for enabling adopt_existing_on_first_attach
  let adoptConfirm = $state(false);

  function autosave() {
    const snap = structuredClone($state.snapshot(p)) as Prefs;
    if (JSON.stringify(snap) === baseline) return;
    saver.schedule(snap);
  }

  function set<K extends keyof Prefs>(k: K, v: Prefs[K]) {
    p = { ...p, [k]: v };
    autosave();
  }

  // capacity_cap as GiB/TiB
  const cap = $derived(bytesToBigUnit(p.capacity_cap));
  let capValue = $state<number | null>(null);
  let capUnit = $state<'GiB' | 'TiB'>('GiB');
  $effect(() => {
    capValue = cap.value;
    capUnit = cap.unit;
  });
  function applyCap() {
    set('capacity_cap', bigUnitToBytes(capValue, capUnit));
  }

  // byte-input helpers (GiB)
  function gibInput(bytes: number): number {
    return +(bytes / 1024 ** 3).toFixed(2);
  }
  function setGib(k: 'reserve_bytes' | 'buffer_bytes', gib: number) {
    set(k, Math.round((isNaN(gib) ? 0 : gib) * 1024 ** 3));
  }

  // scope prefixes as textarea
  const scopePrefixes = $derived((p.management_scope.prefixes ?? []).join('\n'));
  function setScopeMode(mode: ScopeMode) {
    set('management_scope', { ...p.management_scope, mode });
  }
  function setScopePrefixes(text: string) {
    const prefixes = text.split('\n').map((s) => s.trim()).filter(Boolean);
    set('management_scope', { ...p.management_scope, prefixes });
  }

  const objectiveOpts = [
    { v: 'balanced', l: '均衡' },
    { v: 'max_upload', l: '最大化上传' },
    { v: 'max_bonus', l: '最大化魔力' },
  ];
  const evictionOpts = [
    { v: 'preserve_large', l: '保留大体积' },
    { v: 'fewest_deletions', l: '最少删除数' },
    { v: 'min_overshoot', l: '最小超额' },
  ];
  const timingOpts = [
    { v: 'on_pressure', l: '空间压力时' },
    { v: 'eager_buffer', l: '积极预留缓冲' },
    { v: 'replace_on_better', l: '更优时替换' },
  ];
  const scopeOpts: { v: ScopeMode; l: string }[] = [
    { v: 'by_tag', l: '按标签' },
    { v: 'by_path', l: '按路径' },
    { v: 'by_tag_and_path', l: '标签+路径' },
    { v: 'off', l: '关闭' },
  ];

  // per-option help text shown beneath each select (describes the CURRENT value)
  const OBJECTIVE_DESC: Record<string, string> = {
    balanced: '均衡：上传量与魔力值并重。新 free 热种吃上传爆发，大体积冷门种留着攒魔力。适合多数人。',
    max_upload: '上传量优先：偏好有下载者的热门种、看重上传速率与 free。冲分享率/追上传量用；但热种做种人多、单种收益衰减快。',
    max_bonus: '魔力值优先：偏好大体积、冷门、长期持有的种子（魔力≈体积×做种时长，人少加成高）。适合稳定攒魔力换上传量/邀请。',
  };
  const EVICTION_DESC: Record<string, string> = {
    preserve_large: '保大删小：优先删多个小种，保住大种的持续收益（默认）。',
    fewest_deletions: '少删几个：优先删一个大种来覆盖所需空间，减少删除次数。',
    min_overshoot: '刚好够用：挑「刚好腾够」的组合，最小化误删的总体量。',
  };
  const TIMING_DESC: Record<string, string> = {
    on_pressure: '空间不足才回收：可用空间低于「预留空间」时才删（默认）。最大化总做种体量与魔力。',
    eager_buffer: '提前留缓冲：始终多留一段空闲，提前清掉低价值种，给新出现的高价值 free 种留位。',
    replace_on_better: '有更好的就替换：空间够也会用明显更高价值的新种，替换掉现有最低价值的种（受最小持有时长/HnR 保护约束）。',
  };
  const SCOPE_DESC: Record<string, string> = {
    by_tag: '按标签：只管由 autopt 打了 autopt 标签的种子，与手动种子物理隔离，最安全（默认）。',
    by_path: '按保存路径：只管保存路径在指定目录（前缀）下的种子。',
    by_tag_and_path: '标签+路径：两者都满足才管，更严格。',
    off: '管理全部（危险）：管下载器里所有种子，包括你手动加的！仅在专用于 autopt 的下载器使用。',
  };

  function onReclaimMode(live: boolean) {
    if (live) liveConfirm = true;
    else set('reclaim_mode', 'dry_run');
  }

  function onAdopt(on: boolean) {
    if (on) adoptConfirm = true;
    else set('adopt_existing_on_first_attach', false);
  }
</script>

<div class="panel overflow-hidden">
  <div class="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--color-line)] px-5 py-4">
    <div>
      <h3 class="text-sm font-bold">偏好设置 (Prefs)</h3>
      <p class="mt-0.5 text-xs text-[var(--color-ink-faint)]">控制养种策略、空间回收与运行节奏</p>
    </div>
    <div class="flex items-center gap-2">
      <SaveStatus status={saver.status} />
    </div>
  </div>

  <div class="space-y-7 p-5">
    <!-- 策略 -->
    <section class="space-y-4">
      <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-amber)]">养种策略</h4>
      <div class="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        <Field label="优化目标 (objective)" hint="整体倾向，决定回收时「谁更值得保留」的默认权重。">
          <select class="field" value={p.objective} onchange={(e) => set('objective', (e.currentTarget as HTMLSelectElement).value as Prefs['objective'])}>
            {#each objectiveOpts as o (o.v)}<option value={o.v} title={OBJECTIVE_DESC[o.v]}>{o.l}</option>{/each}
          </select>
          <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">{OBJECTIVE_DESC[p.objective]}</p>
        </Field>
        <Field label="驱逐策略 (eviction)" hint="需要腾空间、且多个种子价值相近时，优先删哪些。">
          <select class="field" value={p.eviction} onchange={(e) => set('eviction', (e.currentTarget as HTMLSelectElement).value as Prefs['eviction'])}>
            {#each evictionOpts as o (o.v)}<option value={o.v} title={EVICTION_DESC[o.v]}>{o.l}</option>{/each}
          </select>
          <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">{EVICTION_DESC[p.eviction]}</p>
        </Field>
        <Field label="回收时机 (reclaim_timing)" hint="什么时候开始删种腾地方。">
          <select class="field" value={p.reclaim_timing} onchange={(e) => set('reclaim_timing', (e.currentTarget as HTMLSelectElement).value as Prefs['reclaim_timing'])}>
            {#each timingOpts as o (o.v)}<option value={o.v} title={TIMING_DESC[o.v]}>{o.l}</option>{/each}
          </select>
          <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">{TIMING_DESC[p.reclaim_timing]}</p>
        </Field>
      </div>
    </section>

    <!-- 安全开关 -->
    <section class="hairline space-y-4 pt-6">
      <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-danger)]">安全 · 高风险开关</h4>

      <div class="rounded-lg border p-3.5" style="border-color:{p.reclaim_mode === 'live' ? 'rgba(240,86,106,0.4)' : 'var(--color-line)'};background:{p.reclaim_mode === 'live' ? 'rgba(240,86,106,0.06)' : 'transparent'};">
        <div class="flex items-center justify-between gap-3">
          <div>
            <div class="text-sm font-semibold">回收方式 (reclaim_mode)</div>
            <div class="text-xs text-[var(--color-ink-faint)]">「仅模拟（不删除）」只演示会删哪些、不动数据；「实际删除（会真删）」会真实删除种子与磁盘文件。</div>
          </div>
          <Toggle checked={p.reclaim_mode === 'live'} danger onchange={onReclaimMode} label={p.reclaim_mode === 'live' ? '实际删除（会真删）' : '仅模拟（不删除）'} />
        </div>
        {#if p.reclaim_mode === 'live'}
          <p class="mt-2 text-[0.7rem] text-[var(--color-danger)]">⚠ 已开启实际删除，请确认你的保留规则正确无误。</p>
        {/if}
      </div>

      <div class="grid gap-4 sm:grid-cols-2">
        <div class="flex items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
          <div><div class="text-sm font-semibold">自动下载 (auto_download)</div><div class="text-xs text-[var(--color-ink-faint)]">命中准入规则的种子自动加入下载器——autopt 的核心功能，默认开启。关闭则只列出候选、不实际加种。</div></div>
          <Toggle checked={p.auto_download} onchange={(v) => set('auto_download', v)} danger={!p.auto_download} />
        </div>
        <div class="flex items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
          <div><div class="text-sm font-semibold">允许突破 HnR (allow_break_hnr)</div><div class="text-xs text-[var(--color-ink-faint)]">空间极度紧张时，允许删除还没达到最小做种时长/分享率的种子。默认关——开启可能招致站点 H&R 处罚。</div></div>
          <Toggle checked={p.allow_break_hnr} onchange={(v) => set('allow_break_hnr', v)} danger={!p.allow_break_hnr} />
        </div>
      </div>

      {#if p.auto_download}<p class="text-[0.7rem] text-[var(--color-warn)]">⚠ 自动下载已开启，autopt 将按准入规则主动占用磁盘空间。</p>{/if}
      {#if p.allow_break_hnr}<p class="text-[0.7rem] text-[var(--color-warn)]">⚠ 允许打破 HnR 可能导致账号被站点处罚。</p>{/if}

      <div class="flex items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
        <div><div class="text-sm font-semibold">首次自动接管 (adopt_existing_on_first_attach)</div><div class="text-xs text-[var(--color-ink-faint)]">新加入的下载器若没有任何 autopt 标签种子，就把它里面全部现有种子打标签纳管。默认关——开启会接管该下载器里你已有的所有种子。</div></div>
        <Toggle checked={p.adopt_existing_on_first_attach} onchange={onAdopt} />
      </div>
      {#if p.adopt_existing_on_first_attach}<p class="text-[0.7rem] text-[var(--color-warn)]">⚠ 首次连接下载器时会自动接管全部现有种子并纳入管理。</p>{/if}
    </section>

    <!-- 管理范围 -->
    <section class="hairline space-y-4 pt-6">
      <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-info)]">管理范围 (management_scope)</h4>
      <div class="grid gap-4 sm:grid-cols-2">
        <Field label="范围模式" warn={p.management_scope.mode === 'off' ? '已关闭：autopt 将不限定管理范围，可能管理下载器中所有种子。' : p.management_scope.mode !== 'by_tag' ? '非「按标签」模式需谨慎，确保路径前缀配置正确。' : null}>
          <select class="field" value={p.management_scope.mode} onchange={(e) => setScopeMode((e.currentTarget as HTMLSelectElement).value as ScopeMode)}>
            {#each scopeOpts as o (o.v)}<option value={o.v} title={SCOPE_DESC[o.v]}>{o.l}</option>{/each}
          </select>
          <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">{SCOPE_DESC[p.management_scope.mode]}</p>
        </Field>
        {#if p.management_scope.mode === 'by_path' || p.management_scope.mode === 'by_tag_and_path'}
          <Field label="路径前缀（每行一个）">
            <textarea class="field" rows="3" value={scopePrefixes} oninput={(e) => setScopePrefixes((e.currentTarget as HTMLTextAreaElement).value)} placeholder="/downloads/autopt"></textarea>
          </Field>
        {/if}
      </div>
    </section>

    <!-- 空间 -->
    <section class="hairline space-y-4 pt-6">
      <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-teal)]">空间与容量</h4>
      <div class="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        <Field label="预留空间 reserve (GiB)" hint={`始终保留的最小空闲，可用空间低于它就触发回收。当前 ${fmtBytes(p.reserve_bytes)}`}>
          <input class="field" type="number" min="0" step="1" value={gibInput(p.reserve_bytes)} oninput={(e) => setGib('reserve_bytes', +(e.currentTarget as HTMLInputElement).value)} />
        </Field>
        <Field label="缓冲空间 buffer (GiB)" hint={`仅「提前留缓冲」时生效，在预留之外再多留的空闲。当前 ${fmtBytes(p.buffer_bytes)}`}>
          <input class="field" type="number" min="0" step="1" value={gibInput(p.buffer_bytes)} oninput={(e) => setGib('buffer_bytes', +(e.currentTarget as HTMLInputElement).value)} />
        </Field>
        <Field label="容量上限 capacity_cap" hint={p.capacity_cap == null ? 'autopt 最多占用的空间（如 1TB）；留空=不限制。' : `autopt 最多占用的空间；当前 ${fmtBytes(p.capacity_cap)}`}>
          <div class="flex gap-2">
            <input class="field" type="number" min="0" step="0.1" placeholder="无限制" bind:value={capValue} oninput={applyCap} />
            <select class="field !w-24" bind:value={capUnit} onchange={applyCap}>
              <option value="GiB">GiB</option>
              <option value="TiB">TiB</option>
            </select>
          </div>
        </Field>
      </div>
      <button class="btn btn-ghost btn-xs" onclick={() => { capValue = null; set('capacity_cap', null); }}>清除容量上限</button>
    </section>

    <!-- 做种 -->
    <section class="hairline space-y-4 pt-6">
      <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-violet)]">做种参数</h4>
      <div class="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        <Field label="最小做种时长 (小时)" hint={`种子至少做种这么久才算满足 HnR、可被回收，既保护新种又避免 H&R。= ${(p.min_seed_secs / 3600).toFixed(1)} 小时`}>
          <input class="field" type="number" min="0" step="1" value={+(p.min_seed_secs / 3600).toFixed(2)} oninput={(e) => set('min_seed_secs', Math.round(+(e.currentTarget as HTMLInputElement).value * 3600))} />
        </Field>
        <Field label="目标分享率 target_ratio" hint="达到此分享率才算满足 HnR（与最小做种时长共同判定）。0=不按分享率判定。">
          <input class="field" type="number" min="0" step="0.1" value={p.target_ratio} oninput={(e) => set('target_ratio', +(e.currentTarget as HTMLInputElement).value)} />
        </Field>
        <Field label="每轮最多加种 max_add_per_cycle" hint="每次扫描最多自动添加多少个，避免一次塞太多。">
          <input class="field" type="number" min="0" step="1" value={p.max_add_per_cycle} oninput={(e) => set('max_add_per_cycle', Math.round(+(e.currentTarget as HTMLInputElement).value))} />
        </Field>
      </div>
    </section>

    <!-- 添加行为 -->
    <section class="hairline space-y-4 pt-6">
      <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-ink-dim)]">添加行为</h4>
      <div class="grid gap-4 sm:grid-cols-2">
        <Field label="保存路径 save_path" hint="加种时用的下载目录；留空=用下载器默认。">
          <input class="field" value={p.save_path ?? ''} oninput={(e) => set('save_path', (e.currentTarget as HTMLInputElement).value || null)} placeholder="（默认）" />
        </Field>
        <Field label="分类 category" hint="加种时给种子设置的下载器分类；留空=不设。">
          <input class="field" value={p.category ?? ''} oninput={(e) => set('category', (e.currentTarget as HTMLInputElement).value || null)} placeholder="（无）" />
        </Field>
      </div>
      <div class="flex items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
        <div><div class="text-sm font-semibold">添加后暂停 (paused_on_add)</div><div class="text-xs text-[var(--color-ink-faint)]">加种后先暂停、不立即开始，便于检查后再手动开始。默认开。</div></div>
        <Toggle checked={p.paused_on_add} onchange={(v) => set('paused_on_add', v)} />
      </div>
    </section>

    <!-- 节奏 -->
    <section class="hairline space-y-4 pt-6">
      <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-ink-dim)]">运行节奏（秒）</h4>
      <p class="-mt-2 text-[0.7rem] text-[var(--color-ink-faint)]">三个后台任务各自的运行周期。</p>
      <div class="grid gap-4 sm:grid-cols-3">
        <Field label="扫描 scan_interval" hint="多久找一次新种。">
          <input class="field" type="number" min="1" step="1" value={p.scan_interval_secs} oninput={(e) => set('scan_interval_secs', Math.round(+(e.currentTarget as HTMLInputElement).value))} />
        </Field>
        <Field label="监控 monitor_interval" hint="多久刷新一次做种状态。">
          <input class="field" type="number" min="1" step="1" value={p.monitor_interval_secs} oninput={(e) => set('monitor_interval_secs', Math.round(+(e.currentTarget as HTMLInputElement).value))} />
        </Field>
        <Field label="回收 reclaim_interval" hint="多久评估一次删种。">
          <input class="field" type="number" min="1" step="1" value={p.reclaim_interval_secs} oninput={(e) => set('reclaim_interval_secs', Math.round(+(e.currentTarget as HTMLInputElement).value))} />
        </Field>
      </div>
    </section>
  </div>
</div>

<!-- live mode confirm -->
<Modal open={liveConfirm} title="切换到实盘模式？" tone="danger" onclose={() => (liveConfirm = false)}>
  <p>实盘 (LIVE) 模式下，autopt 将<strong class="text-[var(--color-danger)]">真实删除种子及其磁盘源文件</strong>以回收空间。请确认你的保留规则已正确配置。</p>
  <p class="mt-2 text-xs text-[var(--color-ink-faint)]">确认后将自动保存。</p>
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={() => (liveConfirm = false)}>取消</button>
    <button class="btn btn-danger-solid" onclick={() => { set('reclaim_mode', 'live'); liveConfirm = false; }}>我已了解，切换为实盘</button>
  {/snippet}
</Modal>

<!-- adopt-on-first-attach confirm -->
<Modal open={adoptConfirm} title="开启首次自动接管？" tone="warn" onclose={() => (adoptConfirm = false)}>
  <p>新加入的下载器若没有任何 autopt 标签种子，会自动给它里面<strong class="text-[var(--color-warn)]">全部现有种子</strong>打标签并纳入 autopt 管理（受保留规则与回收策略影响）。确认开启？</p>
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={() => (adoptConfirm = false)}>取消</button>
    <button class="btn btn-primary" onclick={() => { set('adopt_existing_on_first_attach', true); adoptConfirm = false; }}>确认开启</button>
  {/snippet}
</Modal>
