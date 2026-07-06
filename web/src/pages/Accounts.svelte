<script lang="ts">
  import { api } from '../lib/api';
  import { configStore } from '../lib/config.svelte';
  import { router } from '../lib/router.svelte';
  import type { AccountCfg, RulesSchema } from '../lib/types';
  import { toasts } from '../lib/events.svelte';
  import PageHeader from '../components/PageHeader.svelte';
  import Badge from '../components/Badge.svelte';
  import SaveStatus from '../components/SaveStatus.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import AccountEditor from '../components/AccountEditor.svelte';
  import Modal from '../components/Modal.svelte';
  import Field from '../components/Field.svelte';

  let schema = $state<RulesSchema | null>(null);

  async function load() {
    await configStore.load();
    if (!schema) api.rulesSchema().then((s) => (schema = s)).catch(() => {});
  }
  $effect(() => {
    load();
    return () => configStore.flush();
  });

  const cfg = $derived(configStore.cfg);
  const accountIds = $derived(cfg ? cfg.accounts.map((a) => a.id) : []);

  function patchAccount(i: number, next: AccountCfg) {
    if (!cfg) return;
    cfg.accounts[i] = next;
    configStore.touch();
  }

  // ---- add account ----
  let addOpen = $state(false);
  let newId = $state('');
  let newKind = $state('');
  let adding = $state(false);

  $effect(() => {
    if (addOpen && cfg && !newKind) newKind = cfg.site_types[0]?.kind ?? 'mteam';
  });

  async function createAccount() {
    if (!cfg) return;
    const id = newId.trim();
    if (!id) { toasts.err('请填写账号 ID'); return; }
    if (cfg.accounts.some((a) => a.id === id)) { toasts.err('账号 ID 已存在'); return; }
    const st = cfg.site_types.find((s) => s.kind === newKind);
    const blank: AccountCfg = {
      id,
      kind: newKind || (st?.kind ?? 'mteam'),
      has_api_key: false,
      scan_cron: null,
      deep_scan_cron: null,
      reclaim_cron: null,
      monitor_cron: null,
      upload_rules: { rules: [] },
      bonus_rules: { rules: [] },
      retention_rules: { rules: [] },
      min_seed_secs: null,
      hnr_target_ratio: null,
      allow_break_hnr: false,
      allow_paid_download: false,
      paid_min_ratio: 0,
      paid_min_surplus_gb: 100,
      upload_share: 50,
      recommend_strictness: 50,
      auto_tune: true,
      max_add_per_cycle: 5,
      enabled: true,
      include_adult: false,
      downloaders: [],
    };
    adding = true;
    cfg.accounts = [...cfg.accounts, blank];
    const ok = await configStore.saveNow();
    adding = false;
    if (ok) {
      toasts.ok('账号已添加');
      addOpen = false;
      newId = '';
      newKind = '';
    } else {
      // rollback on failure
      cfg.accounts = cfg.accounts.filter((a) => a.id !== id);
    }
  }

  // ---- delete account ----
  let delTarget = $state<AccountCfg | null>(null);
  async function confirmDelete() {
    if (!cfg || !delTarget) return;
    const id = delTarget.id;
    const prev = cfg.accounts;
    cfg.accounts = cfg.accounts.filter((a) => a.id !== id);
    delTarget = null;
    const ok = await configStore.saveNow();
    if (ok) toasts.ok('账号已删除');
    else cfg.accounts = prev;
  }
</script>

<PageHeader title="账号" subtitle="养号核心单元 · 凭据、调度、规则、评分与下载器">
  {#snippet actions()}
    <SaveStatus status={configStore.status} />
    <button class="btn btn-primary" onclick={() => (addOpen = true)} disabled={!cfg}>+ 添加账号</button>
    <button class="btn btn-ghost" onclick={load}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-3-6.7M21 3v5h-5"/></svg>
      刷新
    </button>
  {/snippet}
</PageHeader>

{#if configStore.loading}
  <div class="space-y-4">{#each Array(2) as _, i (i)}<div class="skel h-24"></div>{/each}</div>
{:else if configStore.error}
  <div class="panel-flat flex flex-col items-center gap-3 px-6 py-12 text-center">
    <Badge tone="danger" dot>加载错误</Badge>
    <p class="text-sm text-[var(--color-ink-dim)]">{configStore.error}</p>
    <button class="btn btn-primary" onclick={load}>重试</button>
  </div>
{:else if cfg}
  <!-- same-IP warnings banner -->
  {#if cfg.same_ip_warnings.length}
    <div class="mb-5 rounded-lg border px-4 py-3.5" style="border-color:rgba(240,86,106,0.5);background:rgba(240,86,106,0.08);">
      <div class="flex items-center gap-2 text-sm font-bold text-[var(--color-danger)]">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d="M12 9v4M12 17h.01M10.3 3.9 1.8 18a2 2 0 0 0 1.7 3h17a2 2 0 0 0 1.7-3L13.7 3.9a2 2 0 0 0-3.4 0z"/></svg>
        同公网 IP 风险警告（封号高危）
      </div>
      <ul class="num mt-2 space-y-1 text-xs text-[var(--color-ink-dim)]">
        {#each cfg.same_ip_warnings as w (w)}<li>· {w}</li>{/each}
      </ul>
    </div>
  {/if}

  {#if cfg.accounts.length === 0}
    <EmptyState title="尚未配置账号" hint="添加一个账号（养号单元），填入凭据、规则与下载器。">
      <button class="btn btn-primary" onclick={() => (addOpen = true)}>+ 添加账号</button>
    </EmptyState>
  {:else}
    <div class="space-y-4">
      {#each cfg.accounts as account, i (account.id)}
        <AccountEditor
          {account}
          siteTypes={cfg.site_types}
          {schema}
          {accountIds}
          openTarget={router.query.acct ? { acct: router.query.acct, dl: router.query.dl ?? null } : null}
          onpatch={(next) => patchAccount(i, next)}
          onsavenow={() => configStore.saveNow()}
          ondelete={() => (delTarget = account)}
        />
      {/each}
    </div>
  {/if}
{/if}

<Modal open={addOpen} title="添加账号" onclose={() => { if (!adding) addOpen = false; }}>
  <div class="space-y-4">
    <Field label="账号 ID" hint="唯一标识，例如 mteam-main。">
      <input class="field" bind:value={newId} placeholder="mteam-main" />
    </Field>
    <Field label="站点类型 kind" hint="决定继承的默认计划与 HnR。">
      <select class="field" bind:value={newKind}>
        {#each cfg?.site_types ?? [] as st (st.kind)}<option value={st.kind}>{st.kind}</option>{/each}
      </select>
    </Field>
    <p class="text-xs text-[var(--color-ink-faint)]">创建后即可设置 API 密钥、规则与下载器。</p>
  </div>
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={() => (addOpen = false)} disabled={adding}>取消</button>
    <button class="btn btn-primary" onclick={createAccount} disabled={adding}>{adding ? '创建中…' : '创建'}</button>
  {/snippet}
</Modal>

<Modal open={!!delTarget} title="删除账号？" tone="danger" onclose={() => (delTarget = null)}>
  {#if delTarget}
    <p>将删除账号 <strong class="text-[var(--color-danger)]">「{delTarget.id}」</strong> 及其全部下载器与规则配置。</p>
    <p class="mt-2 text-xs text-[var(--color-ink-faint)]">不会删除磁盘上的种子文件，但 autopt 将不再管理它们。</p>
  {/if}
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={() => (delTarget = null)}>取消</button>
    <button class="btn btn-danger-solid" onclick={confirmDelete}>删除</button>
  {/snippet}
</Modal>
