<script lang="ts">
  import type {
    AccountCfg, DownloaderCfg, SiteTypeCfg, RuleSet, Rule, RulesSchema, DryRunSample,
  } from '../lib/types';
  import { api, ApiError } from '../lib/api';
  import { toasts } from '../lib/events.svelte';
  import { fmtBytes, fmtDurationShort } from '../lib/format';
  import Field from './Field.svelte';
  import Toggle from './Toggle.svelte';
  import Badge from './Badge.svelte';
  import CronPreset from './CronPreset.svelte';
  import RuleEditor from './RuleEditor.svelte';
  import RhaiHelp from './RhaiHelp.svelte';
  import DryRunPanel from './DryRunPanel.svelte';
  import DownloaderEditor from './DownloaderEditor.svelte';
  import Modal from './Modal.svelte';

  interface Props {
    account: AccountCfg;
    siteTypes: SiteTypeCfg[];
    schema: RulesSchema | null;
    /** all configured account ids — used as site_id rule options */
    accountIds: string[];
    /** mutate the account in place, then notify parent to persist (debounced) */
    onpatch: (next: AccountCfg) => void;
    /** request immediate persistence (structural / credential changes) */
    onsavenow: () => Promise<boolean>;
    ondelete: () => void;
    /** 跨页联动：从仪表盘点账号/下载器跳来时，自动展开该账号（并打开指定下载器的编辑卡）。 */
    openTarget?: { acct: string; dl?: string | null } | null;
  }
  let { account, siteTypes, schema, accountIds, onpatch, onsavenow, ondelete, openTarget = null }: Props = $props();

  const siteType = $derived(siteTypes.find((s) => s.kind === account.kind) ?? null);

  function patch(p: Partial<AccountCfg>) {
    onpatch({ ...account, ...p });
  }

  // ---- api key ----
  let apiKey = $state('');
  function setApiKey(v: string) {
    apiKey = v;
    patch({ api_key: v });
  }

  // ---- HnR inherit toggles ----
  function inheritHnRSeed(on: boolean) {
    patch({ min_seed_secs: on ? null : (siteType?.hnr_min_seed_secs ?? 0) });
  }
  function inheritRatio(on: boolean) {
    patch({ hnr_target_ratio: on ? null : (siteType?.hnr_target_ratio ?? 0) });
  }

  // ---- 养号偏好「自动调节」（像自动换挡：开启后由浮动自适应实时调档，滑条只读显示当前档位）----
  const autoTune = $derived(account.auto_tune ?? true);
  // 运行态实时档位（每轮扫描后端算好；开启自动调节时轮询 dashboard 取回，回显到滑条）。
  let liveAdaptive = $state<{ kappa: number; upload_share: number; strictness: number; up_util: number | null } | null>(null);
  $effect(() => {
    // 仅在开启自动调节时轮询（κ 每 5 分钟扫描才变，10s 轮询足够及时且轻量）。
    if (!autoTune) { liveAdaptive = null; return; }
    let alive = true;
    const pull = async () => {
      try {
        const d = await api.dashboard();
        if (!alive) return;
        liveAdaptive = d.accounts.find((a) => a.id === account.id)?.adaptive ?? null;
      } catch { /* 忽略瞬时失败 */ }
    };
    pull();
    const h = setInterval(pull, 10000);
    return () => { alive = false; clearInterval(h); };
  });
  // 上行占比滑条显示值：自动调节开 + 有实时档位 → 显示后端自适应当前档位（只读）；否则显示用户手动配额。
  const uploadShare = $derived(
    autoTune && liveAdaptive ? liveAdaptive.upload_share : (account.upload_share ?? 50),
  );
  const strictness = $derived(autoTune && liveAdaptive ? liveAdaptive.strictness : (account.recommend_strictness ?? 50));
  function strictnessLabel(s: number): string {
    if (s <= 20) return '宽松';
    if (s <= 40) return '较宽松';
    if (s <= 60) return '均衡';
    if (s <= 80) return '较严格';
    return '严格';
  }

  // ---- rules（刷上行 / 刷魔力 / 回收三套，本地草稿，需点「保存规则」才持久化）----
  type Tab = 'upload' | 'bonus' | 'retention';
  const RULE_TABS: { v: Tab; l: string }[] = [
    { v: 'upload', l: '刷上行规则' },
    { v: 'bonus', l: '刷魔力规则' },
    { v: 'retention', l: '回收规则' },
  ];
  let ruleTab = $state<Tab>('upload');

  function rulesSig(u: RuleSet, b: RuleSet, r: RuleSet): string {
    return JSON.stringify(u) + '|' + JSON.stringify(b) + '|' + JSON.stringify(r);
  }
  function cloneRules(a: AccountCfg): { upload: RuleSet; bonus: RuleSet; retention: RuleSet } {
    return {
      upload: structuredClone($state.snapshot(a.upload_rules)) as RuleSet,
      bonus: structuredClone($state.snapshot(a.bonus_rules)) as RuleSet,
      retention: structuredClone($state.snapshot(a.retention_rules)) as RuleSet,
    };
  }
  // svelte-ignore state_referenced_locally
  let draft = $state(cloneRules(account));
  // svelte-ignore state_referenced_locally
  let syncedSig = $state(rulesSig(account.upload_rules, account.bonus_rules, account.retention_rules));
  $effect(() => {
    const accSig = rulesSig(account.upload_rules, account.bonus_rules, account.retention_rules);
    if (accSig !== syncedSig) {
      if (rulesSig(draft.upload, draft.bonus, draft.retention) === syncedSig) {
        draft = cloneRules(account);
      }
      syncedSig = accSig;
    }
  });

  const activeSet = $derived(
    ruleTab === 'upload' ? draft.upload : ruleTab === 'bonus' ? draft.bonus : draft.retention,
  );
  const rulesDirty = $derived(
    rulesSig(draft.upload, draft.bonus, draft.retention) !==
      rulesSig(account.upload_rules, account.bonus_rules, account.retention_rules),
  );
  let savingRules = $state(false);

  const enrichedFields = $derived(
    schema
      ? schema.fields.map((f) => (f.name === 'site_id' && accountIds.length ? { ...f, options: accountIds } : f))
      : [],
  );

  function updateSet(next: RuleSet) {
    if (ruleTab === 'upload') draft = { ...draft, upload: next };
    else if (ruleTab === 'bonus') draft = { ...draft, bonus: next };
    else draft = { ...draft, retention: next };
  }

  async function saveRules() {
    if (savingRules) return;
    savingRules = true;
    patch({ upload_rules: draft.upload, bonus_rules: draft.bonus, retention_rules: draft.retention });
    const ok = await onsavenow();
    savingRules = false;
    if (ok) {
      syncedSig = rulesSig(draft.upload, draft.bonus, draft.retention);
      toasts.ok('规则已保存');
    }
  }
  function revertRules() {
    draft = cloneRules(account);
    toasts.ok('已撤销未保存的规则改动');
  }
  function updateRule(i: number, r: Rule) {
    updateSet({ rules: activeSet.rules.map((x, j) => (j === i ? r : x)) });
  }
  function removeRule(i: number) {
    updateSet({ rules: activeSet.rules.filter((_, j) => j !== i) });
  }
  function addRule() {
    if (!schema) return;
    const hasSizeGb = schema.fields.some((f) => f.name === 'size_gb');
    const blank: Rule = {
      name: `规则 ${activeSet.rules.length + 1}`,
      conditions: [hasSizeGb ? { field: 'size_gb', op: 'lt', value: '' } : { field: schema.fields[0]?.name ?? 'size_gb', op: 'eq', value: '' }],
      combine: 'and',
      rhai: null,
      enabled: true,
    };
    updateSet({ rules: [...activeSet.rules, blank] });
  }

  // ---- dry-run (account-scoped) ----
  let dryResult = $state<DryRunSample[] | null>(null);
  let dryLoading = $state(false);
  let dryError = $state<string | null>(null);
  let dryOpen = $state(false); // 试运行结果以弹窗展示

  async function runDry(target: 'set' | Rule) {
    dryLoading = true;
    dryError = null;
    dryResult = null;
    dryOpen = true;
    try {
      let res;
      if (target === 'set') {
        res = await api.dryRunRuleSet(account.id, activeSet);
      } else if (target.rhai && target.rhai.trim()) {
        res = await api.dryRunRhai(account.id, target.rhai);
      } else {
        res = await api.dryRunRuleSet(account.id, { rules: [target] });
      }
      dryResult = res.sample;
    } catch (e) {
      dryError = e instanceof ApiError ? e.body || e.message : '试运行失败';
    } finally {
      dryLoading = false;
    }
  }

  // ---- 养号偏好向导：偏好 + 容量 → 推荐规则/评分（上传带宽由后端读自下载器限速）----
  // 不再有「应用推荐」按钮：严格度改动后自动防抖重生成规则；新账号(规则为空)首次打开自动生成一次。
  let recNote = $state<string | null>(null);
  let applying = $state(false);
  let advancedOpen = $state(false);
  // 按用户设定的「目标严格度」生成规则（自适应再在此基础上实时放宽，故规则用目标值而非实时档位）。
  async function applyRecommend(silent = false) {
    if (applying) return;
    applying = true;
    try {
      const target = account.recommend_strictness ?? 50;
      const rec = await api.recommendRules(account.id, target);
      const upload = structuredClone(rec.upload_rules) as RuleSet;
      const bonus = structuredClone(rec.bonus_rules) as RuleSet;
      patch({
        max_add_per_cycle: rec.max_add_per_cycle,
        upload_rules: upload,
        bonus_rules: bonus,
        retention_rules: draft.retention,
      });
      draft = { upload, bonus, retention: draft.retention };
      syncedSig = rulesSig(upload, bonus, draft.retention);
      const ok = await onsavenow();
      recNote = rec.note;
      if (ok && !silent) toasts.ok('已按新严格度重新生成并保存推荐规则');
    } catch (e) {
      if (!silent) toasts.err(e instanceof ApiError ? e.body || e.message : '获取推荐失败');
    } finally {
      applying = false;
    }
  }
  // 严格度滑条改动 → 防抖自动重生成规则（仅手动模式可改；取代旧「应用推荐」按钮）。
  let recTimer: ReturnType<typeof setTimeout> | undefined;
  function scheduleRecommend() {
    clearTimeout(recTimer);
    recTimer = setTimeout(() => void applyRecommend(true), 900);
  }
  // 新账号(规则为空)首次进入编辑器时自动生成一次，避免删掉按钮后无规则可匹配。
  let autoGenFor = $state<string | null>(null);
  $effect(() => {
    const id = account.id;
    const empty =
      (account.upload_rules?.rules?.length ?? 0) === 0 &&
      (account.bonus_rules?.rules?.length ?? 0) === 0;
    if (autoGenFor === id) return;
    autoGenFor = id;
    if (empty) void applyRecommend(true);
  });

  // ---- import / export rules ----
  let importOpen = $state(false);
  let importText = $state('');
  let importMode = $state<'replace' | 'append'>('replace');
  let fileInput = $state<HTMLInputElement | null>(null);

  async function exportRules() {
    const data = JSON.stringify(
      { upload_rules: draft.upload, bonus_rules: draft.bonus, retention_rules: draft.retention },
      null,
      2,
    );
    try {
      await navigator.clipboard.writeText(data);
      toasts.ok('规则 JSON 已复制到剪贴板');
    } catch {
      // fallback: download a file
      const blob = new Blob([data], { type: 'application/json' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `autopt-rules-${account.id}.json`;
      a.click();
      URL.revokeObjectURL(url);
      toasts.ok('规则已导出为文件');
    }
  }

  function onFile(e: Event) {
    const f = (e.currentTarget as HTMLInputElement).files?.[0];
    if (!f) return;
    f.text().then((t) => (importText = t));
  }

  function applyImport() {
    let parsed: { upload_rules?: RuleSet; bonus_rules?: RuleSet; retention_rules?: RuleSet };
    try {
      parsed = JSON.parse(importText);
    } catch {
      toasts.err('JSON 解析失败，请检查格式');
      return;
    }
    const up = parsed.upload_rules?.rules ?? [];
    const bn = parsed.bonus_rules?.rules ?? [];
    const ret = parsed.retention_rules?.rules ?? [];
    if (!Array.isArray(up) || !Array.isArray(bn) || !Array.isArray(ret)) {
      toasts.err('JSON 结构无效（缺少 upload_rules / bonus_rules / retention_rules）');
      return;
    }
    if (importMode === 'replace') {
      draft = { upload: { rules: up }, bonus: { rules: bn }, retention: { rules: ret } };
    } else {
      draft = {
        upload: { rules: [...draft.upload.rules, ...up] },
        bonus: { rules: [...draft.bonus.rules, ...bn] },
        retention: { rules: [...draft.retention.rules, ...ret] },
      };
    }
    toasts.ok(
      (importMode === 'replace' ? '已覆盖导入规则' : '已追加导入规则') + '（记得点「保存规则」生效）',
    );
    importOpen = false;
    importText = '';
  }

  // ---- downloaders ----
  let dlEditor = $state<{ open: boolean; dl: DownloaderCfg | null }>({ open: false, dl: null });
  let adoptTarget = $state<DownloaderCfg | null>(null);
  let adopting = $state(false);
  let dlDelete = $state<DownloaderCfg | null>(null);

  async function saveDownloader(dl: DownloaderCfg): Promise<boolean> {
    const idx = account.downloaders.findIndex((x) => x.id === dlEditor.dl?.id);
    let downloaders: DownloaderCfg[];
    if (idx >= 0) {
      downloaders = account.downloaders.map((x, j) => (j === idx ? dl : x));
    } else {
      downloaders = [...account.downloaders, dl];
    }
    patch({ downloaders });
    const ok = await onsavenow();
    if (ok) toasts.ok(idx >= 0 ? '下载器已更新' : '下载器已添加');
    return ok;
  }

  async function toggleDownloaderEnabled(dl: DownloaderCfg, enabled: boolean) {
    patch({ downloaders: account.downloaders.map((x) => (x.id === dl.id ? { ...x, enabled } : x)) });
    await onsavenow();
  }

  // 账号级「模拟运行测试」：跑一次预览，不实际加种/删种；结果用弹窗展示详细决策日志。
  let dryTesting = $state(false);
  let scanDryOpen = $state(false);
  let scanDryAdded = $state(0);
  let scanDryReport = $state<{ ts: number; level: string; msg: string }[]>([]);
  async function runDryTest() {
    if (dryTesting) return;
    dryTesting = true;
    try {
      const r = await api.scanRun(account.id, true);
      scanDryAdded = r?.added ?? 0;
      scanDryReport = r?.report ?? [];
      scanDryOpen = true;
    } catch (e) {
      toasts.err(e instanceof ApiError ? e.body || e.message : '模拟运行测试失败');
    } finally {
      dryTesting = false;
    }
  }
  // 去掉日志里冗余的「账号 <id> 」前缀，弹窗里更清爽。
  const stripAcct = (m: string) => m.replace(`账号 ${account.id} `, '').replace(`账号 ${account.id}`, '');

  async function confirmDeleteDownloader() {
    if (!dlDelete) return;
    patch({ downloaders: account.downloaders.filter((x) => x.id !== dlDelete!.id) });
    dlDelete = null;
    const ok = await onsavenow();
    if (ok) toasts.ok('下载器已删除');
  }

  async function confirmAdopt() {
    if (!adoptTarget) return;
    adopting = true;
    try {
      const r = await api.adopt(account.id, adoptTarget.id);
      toasts.ok(`已接管 ${r?.adopted ?? 0} 个现有种子`);
      adoptTarget = null;
    } catch (e) {
      toasts.err(e instanceof ApiError ? e.body || e.message : '接管失败');
    } finally {
      adopting = false;
    }
  }

  // collapse/expand the heavy detail body
  let expanded = $state(false);

  // 跨页联动：openTarget 指向本账号时自动展开（并打开指定下载器编辑卡）。仅触发一次，用户之后可自行折叠。
  let handledTarget = '';
  $effect(() => {
    const key = openTarget && openTarget.acct === account.id ? `${openTarget.acct}/${openTarget.dl ?? ''}` : '';
    if (key && key !== handledTarget) {
      handledTarget = key;
      expanded = true;
      if (openTarget?.dl) {
        const d = account.downloaders.find((x) => x.id === openTarget!.dl);
        if (d) dlEditor = { open: true, dl: d };
      }
    }
  });
</script>

<section class="panel overflow-hidden" style="border-left:3px solid {account.enabled ? 'var(--color-amber)' : 'var(--color-line)'};">
  <!-- header -->
  <button class="flex w-full items-center justify-between gap-3 px-5 py-4 text-left" onclick={() => (expanded = !expanded)}>
    <div class="flex min-w-0 items-center gap-2.5">
      <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="var(--color-ink-faint)" stroke-width="2.5" stroke-linecap="round" style="transform:rotate({expanded ? 90 : 0}deg);transition:transform .2s;"><path d="m9 18 6-6-6-6"/></svg>
      <span class="num text-base font-bold">{account.id}</span>
      <Badge tone="info">{account.kind}</Badge>
      {#if account.enabled}<Badge tone="teal" dot>启用</Badge>{:else}<Badge tone="mute">停用</Badge>{/if}
    </div>
    <div class="num flex shrink-0 items-center gap-2 text-xs text-[var(--color-ink-faint)]">
      <span>{account.downloaders.length} 下载器</span>
      <span>· {account.upload_rules.rules.length + account.bonus_rules.rules.length + account.retention_rules.rules.length} 规则</span>
    </div>
  </button>

  {#if expanded}
    <div class="hairline space-y-7 p-5">
      <!-- identity -->
      <section class="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <Field label="站点类型 kind" hint="决定继承的默认计划与 HnR。">
          <select class="field" value={account.kind} onchange={(e) => patch({ kind: (e.currentTarget as HTMLSelectElement).value })}>
            {#each siteTypes as st (st.kind)}<option value={st.kind}>{st.kind}</option>{/each}
            {#if !siteTypes.some((s) => s.kind === account.kind)}<option value={account.kind}>{account.kind}</option>{/if}
          </select>
        </Field>
        <Field label="API 密钥 api_key" hint={account.has_api_key ? '已设置，留空保持不变。' : '账号 API 密钥，加密保存。'}>
          <input class="field" type="password" value={apiKey} oninput={(e) => setApiKey((e.currentTarget as HTMLInputElement).value)} placeholder={account.has_api_key ? '已设置（留空不变）' : '粘贴 API Key'} />
        </Field>
        <Field label="每轮最多加种 max_add_per_cycle" hint="每次扫描最多自动添加多少个。">
          <input class="field" type="number" min="0" step="1" value={account.max_add_per_cycle} oninput={(e) => patch({ max_add_per_cycle: Math.round(+(e.currentTarget as HTMLInputElement).value) })} />
        </Field>
        <div class="flex items-end">
          <div class="flex w-full items-center justify-between rounded-lg border border-[var(--color-line)] p-3">
            <span class="lbl">启用账号</span>
            <Toggle checked={account.enabled} onchange={(v) => patch({ enabled: v })} />
          </div>
        </div>
        <div class="flex items-end">
          <div class="w-full rounded-lg border border-[var(--color-line)] p-3">
            <div class="flex items-center justify-between gap-2">
              <div><span class="lbl">下载成人区</span><div class="text-[0.7rem] text-[var(--color-ink-faint)]">开启后扫描含成人(adult)分区；账号级设置、无站点默认，默认关。</div></div>
              <Toggle checked={account.include_adult} onchange={(v) => patch({ include_adult: v })} />
            </div>
          </div>
        </div>
      </section>

      <!-- schedule: scan + monitor only（回收计划迁至下方「回收」区）-->
      <section class="hairline space-y-4 pt-6">
        <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-amber)]">扫描与监控调度 (cron)</h4>
        <div class="grid gap-5 lg:grid-cols-2">
          <div class="space-y-2"><span class="lbl">扫描 scan_cron</span>
            <CronPreset value={account.scan_cron} inheritedExpr={siteType?.scan_cron ?? null} onchange={(v) => patch({ scan_cron: v })} />
          </div>
          <div class="space-y-2"><span class="lbl">深挖扫描 deep_scan_cron</span>
            <CronPreset value={account.deep_scan_cron} inheritedExpr={siteType?.deep_scan_cron ?? null} onchange={(v) => patch({ deep_scan_cron: v })} />
          </div>
          <div class="space-y-2"><span class="lbl">监控 monitor_cron</span>
            <CronPreset value={account.monitor_cron} inheritedExpr={siteType?.monitor_cron ?? null} onchange={(v) => patch({ monitor_cron: v })} />
          </div>
        </div>
      </section>

      <!-- HnR -->
      <section class="hairline space-y-4 pt-6">
        <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-teal)]">HnR（最小做种 / 达标分享率）</h4>
        <div class="grid gap-4 sm:grid-cols-3">
          <Field label="最小做种时长" hint={account.min_seed_secs == null ? `单位小时 · 继承站点默认（${siteType?.hnr_min_seed_secs ? fmtDurationShort(siteType?.hnr_min_seed_secs) : '无 H&R'}）` : (account.min_seed_secs === 0 ? '单位小时 · 0 = 无 H&R（可随时回收）' : `单位小时 · = ${(account.min_seed_secs / 3600).toFixed(1)} 小时`)}>
            <label class="mb-1.5 flex cursor-pointer items-center gap-2 text-xs text-[var(--color-ink-dim)]">
              <input type="checkbox" class="accent-[var(--color-amber)]" checked={account.min_seed_secs == null} onchange={(e) => inheritHnRSeed((e.currentTarget as HTMLInputElement).checked)} />
              继承站点类型默认
            </label>
            {#if account.min_seed_secs != null}
              <input class="field" type="number" min="0" step="1" value={+(account.min_seed_secs / 3600).toFixed(2)} oninput={(e) => patch({ min_seed_secs: Math.round(+(e.currentTarget as HTMLInputElement).value * 3600) })} />
            {/if}
          </Field>
          <Field label="达标分享率" hint={account.hnr_target_ratio == null ? `hnr_target_ratio · 继承站点默认（${siteType?.hnr_target_ratio ?? 0}）` : 'hnr_target_ratio · 做种到此分享率即视为满足 H&R、可回收。0=不按分享率判定。'}>
            <label class="mb-1.5 flex cursor-pointer items-center gap-2 text-xs text-[var(--color-ink-dim)]">
              <input type="checkbox" class="accent-[var(--color-amber)]" checked={account.hnr_target_ratio == null} onchange={(e) => inheritRatio((e.currentTarget as HTMLInputElement).checked)} />
              继承站点类型默认
            </label>
            {#if account.hnr_target_ratio != null}
              <input class="field" type="number" min="0" step="0.1" value={account.hnr_target_ratio} oninput={(e) => patch({ hnr_target_ratio: +(e.currentTarget as HTMLInputElement).value })} />
            {/if}
          </Field>
          <div class="flex items-start">
            <div class="w-full rounded-lg border p-3.5" style="border-color:{account.allow_break_hnr ? 'rgba(231,185,74,0.45)' : 'var(--color-line)'};background:{account.allow_break_hnr ? 'rgba(231,185,74,0.06)' : 'transparent'};">
              <div class="flex items-center justify-between gap-2">
                <div><div class="text-sm font-semibold">允许突破 HnR</div><div class="text-xs text-[var(--color-ink-faint)]">空间极紧张时删未达标种。</div></div>
                <Toggle checked={account.allow_break_hnr} danger onchange={(v) => patch({ allow_break_hnr: v })} />
              </div>
              {#if account.allow_break_hnr}<p class="mt-2 text-[0.7rem] text-[var(--color-warn)]">⚠ 可能招致站点 H&R 处罚。</p>{/if}
            </div>
          </div>
        </div>
      </section>

      <!-- 非免费下载（消耗下载量，默认关）-->
      <section class="hairline space-y-3 pt-6">
        <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-teal)]">非免费下载（消耗下载量）</h4>
        <div class="rounded-lg border p-3.5" style="border-color:{account.allow_paid_download ? 'rgba(231,185,74,0.45)' : 'var(--color-line)'};background:{account.allow_paid_download ? 'rgba(231,185,74,0.06)' : 'transparent'};">
          <div class="flex items-center justify-between gap-3">
            <div class="pr-3">
              <div class="text-sm font-semibold">允许下载非免费种子</div>
              <div class="text-xs leading-relaxed text-[var(--color-ink-faint)]">
                默认<b>关闭</b>：只下载免费种（零下载量、不伤分享率）。开启后才会下载非免费的<b>官方种</b>等
                （一次下载、永久产魔力），但会消耗下载量——务必设好下方「保护分享率下限」。
              </div>
            </div>
            <Toggle checked={account.allow_paid_download} danger onchange={(v) => patch({ allow_paid_download: v })} />
          </div>
          {#if account.allow_paid_download}
            <div class="hairline mt-3 pt-3">
              <Field label="保护分享率下限" hint="paid_min_ratio · 新增和续下都按全部剩余付费量的两倍投影。当前或投影分享率不足、资料过期时暂停未完成的付费任务，已完成的做种继续。最低为 2.0。">
                <input class="field num" type="number" min="2" step="0.1" value={account.paid_min_ratio} oninput={(e) => patch({ paid_min_ratio: Math.max(2, +(e.currentTarget as HTMLInputElement).value) })} />
              </Field>
              {#if account.paid_min_ratio < 2}
                <p class="mt-1.5 text-[0.7rem] text-[var(--color-warn)]">⚠ 当前存档值低于软件下限，实际按 2.0 生效（付费下载的安全底线，不可低于 2）。</p>
              {/if}
            </div>
            <div class="hairline mt-3 pt-3">
              <Field label="上传冗余下限 (GiB)" hint="paid_min_surplus_gb · 账号累计上传须超出累计下载此值以上才允许付费下载——分享率之外的绝对量安全垫（高分享率但基数小的账号经不起大付费种冲击）。0 = 不启用。">
                <input class="field num" type="number" min="0" step="10" value={account.paid_min_surplus_gb ?? 100} oninput={(e) => patch({ paid_min_surplus_gb: +(e.currentTarget as HTMLInputElement).value })} />
              </Field>
            </div>
          {/if}
        </div>
      </section>

      <!-- 养号偏好向导 -->
      <section class="hairline space-y-4 pt-6">
        <div class="flex items-center justify-between gap-3">
          <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-violet)]">养号偏好</h4>
          <Toggle checked={autoTune} onchange={(v) => { patch({ auto_tune: v }); onsavenow(); }} label="自动调节" />
        </div>
        <p class="-mt-1 text-xs text-[var(--color-ink-faint)]">
          {#if autoTune}
            <span class="text-[var(--color-amber)]">⚡ 自动调节中</span>——严格度与上行占比由系统按上行利用率/养号成熟度实时调档（只读，是「上行 vs 魔力」的真正驱动）{#if liveAdaptive}：当前成熟度 κ={liveAdaptive.kappa.toFixed(2)}{#if liveAdaptive.up_util != null}（上行利用率 {Math.round(liveAdaptive.up_util * 100)}%）{/if}{/if}。关闭后可手动设定严格度与上行配额。
          {:else}
            手动模式：拖动下方「筛选严格度」即依据 m-team 做种公式自动重生成准入规则与评分策略，「上行占比」为手动配额。无需手写规则。
          {/if}
        </p>

        <Field label="筛选严格度：宽松 ⟷ 严格">
          <div class="flex items-center gap-3" class:opacity-60={autoTune}>
            <span class="num text-xs font-semibold text-[var(--color-teal)] whitespace-nowrap">宽松</span>
            <input
              class="flex-1 accent-[var(--color-violet)] disabled:cursor-not-allowed"
              type="range" min="0" max="100" step="5"
              value={strictness}
              disabled={autoTune}
              oninput={(e) => { patch({ recommend_strictness: +(e.currentTarget as HTMLInputElement).value }); scheduleRecommend(); }}
            />
            <span class="num text-xs font-semibold text-[var(--color-violet)] whitespace-nowrap">严格</span>
            <span class="num w-24 text-right text-xs font-bold text-[var(--color-amber)]">{strictnessLabel(strictness)} {strictness}%{#if applying} ⟳{/if}</span>
          </div>
          <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">
            越严格→门槛越高（需求人数更多、free 窗口更长、体积带更窄、每轮更少）：<b>质量更高但数量更少</b>。
            {#if autoTune}<span class="text-[var(--color-amber)]">自动调节中：此处为当前档位（只读）。</span>{:else}改后自动重生成规则生效（无需手动应用）。{/if}
          </p>
        </Field>

        <Field label="上行占比配额：刷上行 ⟷ 刷魔力">
          <div class="flex items-center gap-3" class:opacity-60={autoTune}>
            <span class="num text-xs font-semibold text-[var(--color-teal)] whitespace-nowrap">上行 {uploadShare}%</span>
            <input
              class="flex-1 accent-[var(--color-amber)] disabled:cursor-not-allowed"
              type="range" min="0" max="100" step="5"
              value={uploadShare}
              disabled={autoTune}
              oninput={(e) => patch({ upload_share: +(e.currentTarget as HTMLInputElement).value })}
            />
            <span class="num text-xs font-semibold text-[var(--color-violet)] whitespace-nowrap">魔力 {100 - uploadShare}%</span>
          </div>
          <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">
            每轮加种按此比例分给两类；各类用各自规则筛选、各自评分择优。
            {#if autoTune}<span class="text-[var(--color-amber)]">自动调节中：此处为后端自适应当前档位（只读）；关闭自动调节可手动拖动。</span>
            {:else if uploadShare === 0}<span class="text-[var(--color-warn)]">（0% 上行 = 禁用刷上行：不加上行种、回收也不看上行价值）</span>
            {:else if uploadShare === 100}<span class="text-[var(--color-warn)]">（0% 魔力 = 禁用刷魔力：不加魔力种、回收也不看魔力价值）</span>{/if}
          </p>
        </Field>
        <p class="-mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">规则改动自动保存（约 5s 合并提交）；上传带宽自动读自下载器全局上传限速，无需手填。</p>

        {#if recNote && !autoTune}
          <div class="rounded-lg border px-3.5 py-2.5 text-[0.78rem] leading-relaxed" style="border-color:rgba(157,124,240,0.4);background:rgba(157,124,240,0.06);color:var(--color-ink-dim);">
            <b class="text-[var(--color-violet)]">已生成规则：</b>{recNote}
          </div>
        {/if}

        <button class="text-xs font-semibold text-[var(--color-ink-dim)] underline-offset-2 hover:text-[var(--color-ink)] hover:underline" onclick={() => (advancedOpen = true)}>
          ⚙ 高级：自定义规则{#if rulesDirty}<span class="ml-1 text-[var(--color-warn)]">（有未保存改动）</span>{/if}
        </button>
      </section>


      <!-- 回收（计划 + 保留规则；各下载器的回收策略/容量在下方下载器卡片里编辑，不在此重复）-->
      <section class="hairline space-y-4 pt-6">
        <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-amber)]">回收</h4>
        <div class="grid gap-5 lg:grid-cols-2">
          <div class="space-y-2">
            <span class="lbl">回收计划 reclaim_cron</span>
            <CronPreset value={account.reclaim_cron} inheritedExpr={siteType?.reclaim_cron ?? null} onchange={(v) => patch({ reclaim_cron: v })} />
          </div>
          <div class="space-y-2">
            <span class="lbl">保留规则 retention_rules</span>
            <div class="flex items-center justify-between rounded-lg border border-[var(--color-line)] p-3">
              <div class="text-xs text-[var(--color-ink-faint)]">
                当前 <b class="text-[var(--color-ink)]">{account.retention_rules.rules.length}</b> 条保留规则（命中=回收时保住）。
              </div>
              <button class="btn btn-ghost btn-xs shrink-0" onclick={() => { ruleTab = 'retention'; advancedOpen = true; }}>编辑规则</button>
            </div>
          </div>
        </div>
        <p class="text-[0.7rem] text-[var(--color-ink-faint)]">各下载器的回收策略、容量上限、清槽外僵尸等在下方「下载器」卡片中编辑。</p>
      </section>

      <!-- downloaders -->
      <section class="hairline space-y-4 pt-6">
        <div class="flex flex-wrap items-center justify-between gap-2">
          <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-amber)]">下载器 · {account.downloaders.length}</h4>
          <div class="flex items-center gap-2">
            <button class="btn btn-ghost btn-xs" onclick={runDryTest} disabled={dryTesting} title="跑一次预览：算出会加/会回收什么，但不实际执行（启用的下载器即实际运行）">
              {dryTesting ? '模拟测试中…' : '🧪 模拟运行测试'}
            </button>
            <button class="btn btn-primary btn-xs" onclick={() => (dlEditor = { open: true, dl: null })}>+ 添加下载器</button>
          </div>
        </div>
        <p class="-mt-1 text-[0.7rem] leading-snug text-[var(--color-danger)]">⚠ 同一站点的多个账号切勿共用同一公网 IP 的下载器（含同机不同端口/容器），多账号同 IP 是封号高危行为。</p>

        {#if account.downloaders.length === 0}
          <div class="panel-flat px-4 py-6 text-center text-sm text-[var(--color-ink-faint)]">该账号尚无下载器</div>
        {:else}
          <div class="grid gap-3 lg:grid-cols-2">
            {#each account.downloaders as dl (dl.id)}
              <div class="panel-flat p-4">
                <div class="flex items-start justify-between gap-3">
                  <div class="min-w-0">
                    <div class="flex items-center gap-2">
                      <span class="num font-semibold">{dl.id}</span>
                      <Badge tone="info">{dl.reclaim_strategy === 'active' ? '主动回收' : '仅被动回收'}</Badge>
                    </div>
                    <div class="num mt-1 space-y-0.5 text-xs text-[var(--color-ink-faint)]">
                      <div>{dl.kind} · 权重 {dl.weight}</div>
                      <div class="truncate">{dl.url}</div>
                      <div>{dl.username} · {dl.has_password ? '🔒 已设密码' : '无密码'} · 上限 {dl.capacity_cap != null ? fmtBytes(dl.capacity_cap) : '无限'}</div>
                    </div>
                  </div>
                  <button class="btn btn-ghost btn-xs shrink-0" onclick={() => (dlEditor = { open: true, dl })}>编辑</button>
                </div>
                <div class="mt-3 flex items-center justify-between gap-2 border-t border-[var(--color-line-soft)] pt-3">
                  <div class="flex items-center gap-2">
                    <Toggle checked={dl.enabled} onchange={(v) => toggleDownloaderEnabled(dl, v)} label={dl.enabled ? '已启用' : '已停用'} />
                    <span class="text-[0.68rem] text-[var(--color-ink-faint)]">启用即实际运行</span>
                  </div>
                  <button class="btn btn-danger btn-xs" aria-label="删除下载器" onclick={() => (dlDelete = dl)}>
                    <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M3 6h18M8 6V4h8v2M6 6l1 14h10l1-14"/></svg>
                  </button>
                </div>
              </div>
            {/each}
          </div>
        {/if}
      </section>

      <!-- danger: delete account -->
      <section class="hairline flex items-center justify-between pt-6">
        <span class="text-xs text-[var(--color-ink-faint)]">删除账号会同时移除其全部下载器与规则配置（不会删除磁盘文件）。</span>
        <button class="btn btn-danger btn-xs" onclick={ondelete}>删除账号</button>
      </section>
    </div>
  {/if}
</section>

<DownloaderEditor
  open={dlEditor.open}
  dl={dlEditor.dl}
  existingIds={account.downloaders.filter((x) => x.id !== dlEditor.dl?.id).map((x) => x.id)}
  onclose={() => (dlEditor = { open: false, dl: null })}
  onsave={saveDownloader}
  onadopt={() => { if (dlEditor.dl) adoptTarget = dlEditor.dl; }}
/>

<!-- 高级：自定义规则（默认折叠，点按钮弹出） -->
<Modal open={advancedOpen} title="高级：自定义规则" size="lg" onclose={() => (advancedOpen = false)}>
  <div class="space-y-4">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <div class="flex items-center gap-2">
        <span class="text-xs text-[var(--color-ink-dim)]">默认无需手写——「养号偏好·应用推荐」已自动生成。此处可查看/微调。</span>
        {#if rulesDirty}<Badge tone="warn" dot>未保存</Badge>{/if}
      </div>
      <div class="flex items-center gap-2">
        <button class="btn btn-ghost btn-xs" onclick={exportRules}>导出</button>
        <button class="btn btn-ghost btn-xs" onclick={() => { importOpen = true; importText = ''; }}>导入</button>
        <button class="btn btn-ghost btn-xs" onclick={() => runDry('set')} disabled={dryLoading}>试运行当前规则集</button>
      </div>
    </div>

    <div class="flex flex-wrap items-center justify-between gap-2 rounded-lg border px-3 py-2.5"
      style="border-color:{rulesDirty ? 'rgba(231,185,74,0.45)' : 'var(--color-line)'};background:{rulesDirty ? 'rgba(231,185,74,0.06)' : 'transparent'};">
      <div class="text-[0.72rem] leading-snug text-[var(--color-ink-dim)]">
        {#if rulesDirty}规则有未保存的改动——点「保存规则」才会生效。{:else}规则改动需点击保存；其余设置即时自动保存。{/if}
      </div>
      <div class="flex items-center gap-2">
        {#if rulesDirty}<button class="btn btn-ghost btn-xs" onclick={revertRules} disabled={savingRules}>撤销</button>{/if}
        <button class="btn btn-primary btn-xs" onclick={saveRules} disabled={!rulesDirty || savingRules}>{savingRules ? '保存中…' : '保存规则'}</button>
      </div>
    </div>

    <div class="inline-flex rounded-lg border border-[var(--color-line)] bg-[var(--color-surface)] p-1">
      <button class="btn btn-xs {ruleTab === 'upload' ? 'btn-primary' : 'btn-ghost !bg-transparent'}" onclick={() => (ruleTab = 'upload')}>刷上行 · {draft.upload.rules.length}</button>
      <button class="btn btn-xs {ruleTab === 'bonus' ? 'btn-primary' : 'btn-ghost !bg-transparent'}" onclick={() => (ruleTab = 'bonus')}>刷魔力 · {draft.bonus.rules.length}</button>
      <button class="btn btn-xs {ruleTab === 'retention' ? 'btn-primary' : 'btn-ghost !bg-transparent'}" onclick={() => (ruleTab = 'retention')}>回收 · {draft.retention.rules.length}</button>
    </div>

    <div class="grid gap-4 lg:grid-cols-[1fr_18rem]">
      <div class="min-w-0 space-y-3">
        <p class="text-xs text-[var(--color-ink-faint)]">
          {ruleTab === 'upload'
            ? '刷上行规则：命中=作为「刷上行」候选（按上行评分、受上行饱和约束）。'
            : ruleTab === 'bonus'
              ? '刷魔力规则：命中=作为「刷魔力」候选（按魔力评分、受 50 名额约束，官方破例）。同时命中两套则归刷魔力。'
              : '回收规则：保留在管种子（命中=回收时保留）。'}
        </p>
        {#if activeSet.rules.length === 0}
          <div class="panel-flat px-4 py-8 text-center text-sm text-[var(--color-ink-faint)]">尚无规则<div class="mt-3"><button class="btn btn-primary btn-xs" onclick={addRule}>+ 添加规则</button></div></div>
        {:else}
          {#each activeSet.rules as rule, i (i)}
            <RuleEditor {rule} fields={enrichedFields} index={i} onchange={(r) => updateRule(i, r)} onremove={() => removeRule(i)} ondryrun={(r) => runDry(r)} />
          {/each}
          <button class="btn btn-ghost btn-xs w-full" onclick={addRule}>+ 添加规则</button>
        {/if}
      </div>
      <div class="min-w-0"><RhaiHelp {schema} /></div>
    </div>
  </div>
</Modal>

<!-- 试运行结果（弹窗）-->
<Modal open={dryOpen} title="试运行结果" size="lg" onclose={() => { dryOpen = false; dryResult = null; dryError = null; }}>
  <DryRunPanel result={dryResult} loading={dryLoading} error={dryError} />
</Modal>

<!-- 账号级模拟运行测试结果（详细决策日志） -->
<Modal open={scanDryOpen} title="模拟运行结果（未实际执行）" size="xl" onclose={() => (scanDryOpen = false)}>
  <div class="space-y-3">
    <p class="text-sm">
      本轮模拟<strong class="text-[var(--color-amber)]">本应加种 {scanDryAdded} 个</strong>（仅预览，未实际下载/删除）。
      下方为本账号本次扫描的完整决策过程（搜索→准入→选种→加种/换出/跳过及原因）。
    </p>
    {#if scanDryReport.length === 0}
      <div class="panel-flat px-4 py-6 text-center text-sm text-[var(--color-ink-faint)]">本次未产生决策日志（可能未到搜索条件或账号未连接）。</div>
    {:else}
      <div class="hairline-y num max-h-[60vh] space-y-1 overflow-y-auto rounded bg-[var(--color-void)]/40 p-3 text-xs leading-relaxed">
        {#each scanDryReport as ev (ev.ts + ev.msg)}
          <div class="flex gap-2">
            <span
              class="shrink-0 font-semibold"
              class:text-[var(--color-danger)]={ev.level === 'error'}
              class:text-[var(--color-warn)]={ev.level === 'warn'}
              class:text-[var(--color-ink-faint)]={ev.level !== 'error' && ev.level !== 'warn'}
            >{ev.level === 'error' ? '✕' : ev.level === 'warn' ? '⚠' : '·'}</span>
            <span class="text-[var(--color-ink-dim)]">{stripAcct(ev.msg)}</span>
          </div>
        {/each}
      </div>
    {/if}
  </div>
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={() => (scanDryOpen = false)}>关闭</button>
    <button class="btn btn-primary" onclick={runDryTest} disabled={dryTesting}>{dryTesting ? '重跑中…' : '重新模拟'}</button>
  {/snippet}
</Modal>

<!-- import rules -->
<Modal open={importOpen} title="导入规则" onclose={() => (importOpen = false)}>
  <div class="space-y-3">
    <p class="text-xs text-[var(--color-ink-faint)]">粘贴或上传包含 <code class="num text-[var(--color-amber)]">admission_rules</code> 与 <code class="num text-[var(--color-amber)]">retention_rules</code> 的 JSON。</p>
    <div class="flex items-center gap-2">
      <label class="flex items-center gap-1.5 text-xs"><input type="radio" class="accent-[var(--color-amber)]" checked={importMode === 'replace'} onchange={() => (importMode = 'replace')} />覆盖</label>
      <label class="flex items-center gap-1.5 text-xs"><input type="radio" class="accent-[var(--color-amber)]" checked={importMode === 'append'} onchange={() => (importMode = 'append')} />追加</label>
      <button class="btn btn-ghost btn-xs ml-auto" onclick={() => fileInput?.click()}>选择文件…</button>
      <input bind:this={fileInput} type="file" accept="application/json,.json" class="hidden" onchange={onFile} />
    </div>
    <textarea class="field num text-xs" rows="8" bind:value={importText} placeholder={'{\n  "admission_rules": { "rules": [] },\n  "retention_rules": { "rules": [] }\n}'}></textarea>
  </div>
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={() => (importOpen = false)}>取消</button>
    <button class="btn btn-primary" onclick={applyImport} disabled={!importText.trim()}>导入</button>
  {/snippet}
</Modal>

<!-- adopt confirm -->
<Modal open={!!adoptTarget} title="接管全部现有种子？" tone="warn" onclose={() => { if (!adopting) adoptTarget = null; }}>
  {#if adoptTarget}
    <p>该操作会扫描并接管下载器 <strong class="text-[var(--color-warn)]">「{adoptTarget.id}」</strong> 里的全部现有种子，打上管理标签并纳入自动养种/回收范围。</p>
    <p class="mt-2 text-xs text-[var(--color-ink-faint)]">接管不会删除文件；但此后这些种子将受保留规则与回收策略影响。请确认管理范围配置正确。</p>
  {/if}
  {#snippet footer()}
    <button class="btn btn-ghost" disabled={adopting} onclick={() => (adoptTarget = null)}>取消</button>
    <button class="btn btn-primary" disabled={adopting} onclick={confirmAdopt}>{adopting ? '接管中…' : '确认接管'}</button>
  {/snippet}
</Modal>

<!-- delete downloader confirm -->
<Modal open={!!dlDelete} title="删除下载器？" tone="danger" onclose={() => (dlDelete = null)}>
  {#if dlDelete}<p>将从该账号移除下载器 <strong class="text-[var(--color-danger)]">「{dlDelete.id}」</strong> 的配置。该操作不会删除磁盘上的种子文件。</p>{/if}
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={() => (dlDelete = null)}>取消</button>
    <button class="btn btn-danger-solid" onclick={confirmDeleteDownloader}>删除</button>
  {/snippet}
</Modal>
