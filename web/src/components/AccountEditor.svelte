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
  }
  let { account, siteTypes, schema, accountIds, onpatch, onsavenow, ondelete }: Props = $props();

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
    patch({ target_ratio: on ? null : (siteType?.hnr_target_ratio ?? 0) });
  }

  // ---- 配额滑动条：上行类占比 %（0=纯刷魔力，100=纯刷上行）----
  const uploadShare = $derived(account.upload_share ?? 50);
  const strictness = $derived(account.recommend_strictness ?? 50);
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

  // ---- 养号偏好向导：偏好 + 容量 → 推荐规则/评分（上传带宽在 apply 时由后端读自下载器限速）----
  let recNote = $state<string | null>(null);
  let applying = $state(false);
  let advancedOpen = $state(false);
  async function applyRecommend() {
    if (applying) return;
    applying = true;
    try {
      const rec = await api.recommendRules(account.id, strictness);
      const upload = structuredClone(rec.upload_rules) as RuleSet;
      const bonus = structuredClone(rec.bonus_rules) as RuleSet;
      // 应用即自动保存：两套规则 + 每轮加种数一并落库（配额比例由用户的滑动条决定）。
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
      if (ok) toasts.ok('已应用并自动保存推荐：刷上行 + 刷魔力 两套规则');
    } catch (e) {
      toasts.err(e instanceof ApiError ? e.body || e.message : '获取推荐失败');
    } finally {
      applying = false;
    }
  }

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

  // 账号级「模拟运行测试」：跑一次预览，不实际加种/删种
  let dryTesting = $state(false);
  async function runDryTest() {
    if (dryTesting) return;
    dryTesting = true;
    try {
      const r = await api.scanRun(account.id, true);
      toasts.ok(`模拟运行测试完成：本应加 ${r?.added ?? 0} 个（未实际执行，详见实时日志）`);
    } catch (e) {
      toasts.err(e instanceof ApiError ? e.body || e.message : '模拟运行测试失败');
    } finally {
      dryTesting = false;
    }
  }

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
          <div class="flex w-full items-center justify-between rounded-lg border border-[var(--color-line)] p-3">
            <div><span class="lbl">下载成人区</span><div class="text-[0.7rem] text-[var(--color-ink-faint)]">开启后扫描含成人(adult)分区；默认关。</div></div>
            <Toggle checked={account.include_adult === true} onchange={(v) => patch({ include_adult: v })} />
          </div>
        </div>
      </section>

      <!-- schedule -->
      <section class="hairline space-y-4 pt-6">
        <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-amber)]">调度 (cron)</h4>
        <div class="grid gap-5 lg:grid-cols-3">
          <div class="space-y-2"><span class="lbl">扫描 scan_cron</span>
            <CronPreset value={account.scan_cron} inheritedExpr={siteType?.scan_cron ?? null} onchange={(v) => patch({ scan_cron: v })} />
          </div>
          <div class="space-y-2"><span class="lbl">回收 reclaim_cron</span>
            <CronPreset value={account.reclaim_cron} inheritedExpr={siteType?.reclaim_cron ?? null} onchange={(v) => patch({ reclaim_cron: v })} />
          </div>
          <div class="space-y-2"><span class="lbl">监控 monitor_cron</span>
            <CronPreset value={account.monitor_cron} inheritedExpr={siteType?.monitor_cron ?? null} onchange={(v) => patch({ monitor_cron: v })} />
          </div>
        </div>
      </section>

      <!-- HnR -->
      <section class="hairline space-y-4 pt-6">
        <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-teal)]">HnR（最小做种 / 目标分享率）</h4>
        <div class="grid gap-4 sm:grid-cols-3">
          <Field label="最小做种时长 (小时)" hint={account.min_seed_secs == null ? `继承站点默认（${siteType?.hnr_min_seed_secs ? fmtDurationShort(siteType?.hnr_min_seed_secs) : '无 H&R'}）` : (account.min_seed_secs === 0 ? '0 = 无 H&R（可随时回收）' : `= ${(account.min_seed_secs / 3600).toFixed(1)} 小时`)}>
            <label class="mb-1.5 flex cursor-pointer items-center gap-2 text-xs text-[var(--color-ink-dim)]">
              <input type="checkbox" class="accent-[var(--color-amber)]" checked={account.min_seed_secs == null} onchange={(e) => inheritHnRSeed((e.currentTarget as HTMLInputElement).checked)} />
              继承站点类型默认
            </label>
            {#if account.min_seed_secs != null}
              <input class="field" type="number" min="0" step="1" value={+(account.min_seed_secs / 3600).toFixed(2)} oninput={(e) => patch({ min_seed_secs: Math.round(+(e.currentTarget as HTMLInputElement).value * 3600) })} />
            {/if}
          </Field>
          <Field label="目标分享率 target_ratio" hint={account.target_ratio == null ? `继承站点默认（${siteType?.hnr_target_ratio ?? 0}）` : '0=不按分享率判定。'}>
            <label class="mb-1.5 flex cursor-pointer items-center gap-2 text-xs text-[var(--color-ink-dim)]">
              <input type="checkbox" class="accent-[var(--color-amber)]" checked={account.target_ratio == null} onchange={(e) => inheritRatio((e.currentTarget as HTMLInputElement).checked)} />
              继承站点类型默认
            </label>
            {#if account.target_ratio != null}
              <input class="field" type="number" min="0" step="0.1" value={account.target_ratio} oninput={(e) => patch({ target_ratio: +(e.currentTarget as HTMLInputElement).value })} />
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

      <!-- 养号偏好向导 -->
      <section class="hairline space-y-4 pt-6">
        <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-violet)]">养号偏好</h4>
        <p class="-mt-2 text-xs text-[var(--color-ink-faint)]">选偏好 + 填上传带宽，点「应用推荐」即依据 m-team 做种公式自动生成准入规则与评分策略。无需手写规则。</p>

        <Field label="筛选严格度：宽松 ⟷ 严格">
          <div class="flex items-center gap-3">
            <span class="num text-xs font-semibold text-[var(--color-teal)] whitespace-nowrap">宽松</span>
            <input
              class="flex-1 accent-[var(--color-violet)]"
              type="range" min="0" max="100" step="5"
              value={strictness}
              oninput={(e) => patch({ recommend_strictness: +(e.currentTarget as HTMLInputElement).value })}
            />
            <span class="num text-xs font-semibold text-[var(--color-violet)] whitespace-nowrap">严格</span>
            <span class="num w-24 text-right text-xs font-bold text-[var(--color-amber)]">{strictnessLabel(strictness)} {strictness}%</span>
          </div>
          <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">
            越严格→门槛越高（需求人数更多、free 窗口更长、体积带更窄、每轮更少）：<b>质量更高但数量更少</b>。改后点「应用推荐」生效。
          </p>
        </Field>

        <div class="grid gap-3 sm:grid-cols-[1fr_auto]">
          <Field label="加种配额：刷上行 ⟷ 刷魔力">
            <div class="flex items-center gap-3">
              <span class="num text-xs font-semibold text-[var(--color-teal)] whitespace-nowrap">上行 {uploadShare}%</span>
              <input
                class="flex-1 accent-[var(--color-amber)]"
                type="range" min="0" max="100" step="5"
                value={uploadShare}
                oninput={(e) => patch({ upload_share: +(e.currentTarget as HTMLInputElement).value })}
              />
              <span class="num text-xs font-semibold text-[var(--color-violet)] whitespace-nowrap">魔力 {100 - uploadShare}%</span>
            </div>
            <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">
              每轮加种按此比例分给两类；各类用各自规则筛选、各自评分择优。
              {#if uploadShare === 0}<span class="text-[var(--color-warn)]">（0% 上行 = 禁用刷上行：不加上行种、回收也不看上行价值）</span>
              {:else if uploadShare === 100}<span class="text-[var(--color-warn)]">（0% 魔力 = 禁用刷魔力：不加魔力种、回收也不看魔力价值）</span>{/if}
            </p>
          </Field>
          <div class="flex items-end">
            <button class="btn btn-primary btn-sm w-full" onclick={applyRecommend} disabled={applying}>{applying ? '生成中…' : '✨ 应用推荐'}</button>
          </div>
        </div>
        <p class="-mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">上传带宽在应用推荐时<b>自动读自下载器的全局上传限速</b>（无需手填）；下载器未设限速则按默认值估算。</p>

        {#if recNote}
          <div class="rounded-lg border px-3.5 py-2.5 text-[0.78rem] leading-relaxed" style="border-color:rgba(157,124,240,0.4);background:rgba(157,124,240,0.06);color:var(--color-ink-dim);">
            <b class="text-[var(--color-violet)]">推荐已应用：</b>{recNote}
          </div>
        {/if}

        <button class="text-xs font-semibold text-[var(--color-ink-dim)] underline-offset-2 hover:text-[var(--color-ink)] hover:underline" onclick={() => (advancedOpen = true)}>
          ⚙ 高级：自定义规则{#if rulesDirty}<span class="ml-1 text-[var(--color-warn)]">（有未保存改动）</span>{/if}
        </button>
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
