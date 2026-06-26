<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import type { RulesPayload, RulesSchema, Rule, RuleSet, DryRunSample } from '../lib/types';
  import { toasts } from '../lib/events.svelte';
  import PageHeader from '../components/PageHeader.svelte';
  import RuleEditor from '../components/RuleEditor.svelte';
  import RhaiHelp from '../components/RhaiHelp.svelte';
  import DryRunPanel from '../components/DryRunPanel.svelte';
  import EmptyState from '../components/EmptyState.svelte';

  let payload = $state<RulesPayload | null>(null);
  let schema = $state<RulesSchema | null>(null);
  let siteIds = $state<string[]>([]);
  let loading = $state(true);

  // 把已配置的站点 id 注入 site_id 字段，作为下拉选项（避免手输出错）。
  const enrichedFields = $derived(
    schema
      ? schema.fields.map((f) =>
          f.name === 'site_id' && siteIds.length ? { ...f, options: siteIds } : f
        )
      : []
  );
  let saving = $state(false);
  let error = $state<string | null>(null);

  let tab = $state<'admission' | 'retention'>('admission');

  let dryResult = $state<DryRunSample[] | null>(null);
  let dryLoading = $state(false);
  let dryError = $state<string | null>(null);

  async function load() {
    loading = true;
    try {
      const [p, s, cfg] = await Promise.all([api.rules(), api.rulesSchema(), api.config()]);
      payload = p;
      schema = s;
      siteIds = (cfg.sites ?? []).map((x: { id: string }) => x.id);
      error = null;
    } catch (e) {
      error = e instanceof Error ? e.message : '加载失败';
    } finally {
      loading = false;
    }
  }

  $effect(() => { load(); });

  const activeSet = $derived(
    payload ? (tab === 'admission' ? payload.admission_rules : payload.retention_rules) : null
  );

  function updateSet(next: RuleSet) {
    if (!payload) return;
    if (tab === 'admission') payload = { ...payload, admission_rules: next };
    else payload = { ...payload, retention_rules: next };
  }

  function updateRule(i: number, r: Rule) {
    if (!activeSet) return;
    updateSet({ rules: activeSet.rules.map((x, j) => (j === i ? r : x)) });
  }
  function removeRule(i: number) {
    if (!activeSet) return;
    updateSet({ rules: activeSet.rules.filter((_, j) => j !== i) });
  }
  function addRule() {
    if (!activeSet || !schema) return;
    const hasSizeGb = schema.fields.some((f) => f.name === 'size_gb');
    const blank: Rule = {
      name: `规则 ${activeSet.rules.length + 1}`,
      conditions: [
        hasSizeGb
          ? { field: 'size_gb', op: 'lt', value: '' }
          : { field: schema.fields[0]?.name ?? 'size_gb', op: 'eq', value: '' },
      ],
      combine: 'and',
      rhai: null,
      enabled: true,
    };
    updateSet({ rules: [...activeSet.rules, blank] });
  }

  async function save() {
    if (!payload) return;
    saving = true;
    try {
      await api.saveRules(payload);
      toasts.ok('规则已保存');
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '保存失败');
    } finally {
      saving = false;
    }
  }

  async function runDry(target: 'set' | Rule) {
    dryLoading = true;
    dryError = null;
    dryResult = null;
    try {
      let res;
      if (target === 'set') {
        if (!activeSet) return;
        res = await api.dryRunRuleSet(activeSet);
      } else if (target.rhai && target.rhai.trim()) {
        res = await api.dryRunRhai(target.rhai);
      } else {
        res = await api.dryRunRuleSet({ rules: [target] });
      }
      dryResult = res.sample;
    } catch (e) {
      dryError = e instanceof ApiError ? (e.body || e.message) : '试运行失败';
    } finally {
      dryLoading = false;
    }
  }
</script>

<PageHeader title="规则" subtitle="编辑准入与保留规则 · 支持结构化条件与 Rhai 表达式">
  {#snippet actions()}
    <button class="btn btn-ghost" onclick={() => runDry('set')} disabled={!payload || dryLoading}>试运行当前规则集</button>
    <button class="btn btn-primary" onclick={save} disabled={!payload || saving}>
      {saving ? '保存中…' : '保存规则'}
    </button>
  {/snippet}
</PageHeader>

{#if loading}
  <div class="grid gap-4 lg:grid-cols-[1fr_22rem]">
    <div class="space-y-3">{#each Array(3) as _, i (i)}<div class="skel h-40"></div>{/each}</div>
    <div class="skel h-80"></div>
  </div>
{:else if error}
  <div class="panel-flat flex flex-col items-center gap-3 px-6 py-12 text-center">
    <span class="badge b-danger badge-dot">加载错误</span>
    <p class="text-sm text-[var(--color-ink-dim)]">{error}</p>
    <button class="btn btn-primary" onclick={load}>重试</button>
  </div>
{:else if payload && schema && activeSet}
  <!-- tab switch -->
  <div class="mb-4 inline-flex rounded-lg border border-[var(--color-line)] bg-[var(--color-base)] p-1">
    <button class="btn btn-xs {tab === 'admission' ? 'btn-primary' : 'btn-ghost !bg-transparent'}" onclick={() => (tab = 'admission')}>
      准入规则 · {payload.admission_rules.rules.length}
    </button>
    <button class="btn btn-xs {tab === 'retention' ? 'btn-primary' : 'btn-ghost !bg-transparent'}" onclick={() => (tab = 'retention')}>
      保留规则 · {payload.retention_rules.rules.length}
    </button>
  </div>

  <div class="grid gap-4 lg:grid-cols-[1fr_22rem]">
    <!-- left: editors + dry-run -->
    <div class="min-w-0 space-y-4">
      <p class="text-xs text-[var(--color-ink-faint)]">
        {tab === 'admission'
          ? '准入规则决定哪些站点种子会被自动下载（命中=纳入候选）。'
          : '保留规则决定在管种子是否在回收时被保留（命中=保留/受保护）。'}
      </p>

      {#if activeSet.rules.length === 0}
        <EmptyState title="尚无规则" hint="添加一条规则，使用结构化条件或粘贴 AI 生成的 Rhai 表达式。" icon="M9 3v2H5v14h14v-4h2v6H3V3h6zM21.7 4.3a1 1 0 0 1 0 1.4l-9 9-3.5.6.6-3.5 9-9a1 1 0 0 1 1.4 0z">
          <button class="btn btn-primary" onclick={addRule}>+ 添加规则</button>
        </EmptyState>
      {:else}
        <div class="space-y-3">
          {#each activeSet.rules as rule, i (i)}
            <RuleEditor
              {rule}
              fields={enrichedFields}
              index={i}
              onchange={(r) => updateRule(i, r)}
              onremove={() => removeRule(i)}
              ondryrun={(r) => runDry(r)}
            />
          {/each}
        </div>
        <button class="btn btn-ghost w-full" onclick={addRule}>+ 添加规则</button>
      {/if}

      <DryRunPanel result={dryResult} loading={dryLoading} error={dryError} />
    </div>

    <!-- right: help -->
    <div class="min-w-0">
      <RhaiHelp {schema} />
    </div>
  </div>
{/if}
