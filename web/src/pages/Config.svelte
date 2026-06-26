<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import type { Config, SiteCfg, DownloaderCfg } from '../lib/types';
  import { toasts } from '../lib/events.svelte';
  import PageHeader from '../components/PageHeader.svelte';
  import Badge from '../components/Badge.svelte';
  import SiteForm from '../components/SiteForm.svelte';
  import DownloaderForm from '../components/DownloaderForm.svelte';
  import PrefsForm from '../components/PrefsForm.svelte';
  import NetworkForm from '../components/NetworkForm.svelte';
  import Modal from '../components/Modal.svelte';
  import EmptyState from '../components/EmptyState.svelte';
  import SetupWizard from '../components/SetupWizard.svelte';

  let cfg = $state<Config | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);

  let siteForm = $state<{ open: boolean; site: SiteCfg | null }>({ open: false, site: null });
  let dlForm = $state<{ open: boolean; dl: DownloaderCfg | null }>({ open: false, dl: null });

  let adoptTarget = $state<DownloaderCfg | null>(null);
  let adopting = $state(false);

  // setup wizard
  let wizardOpen = $state(false);
  let autoOpened = $state(false);

  async function load() {
    loading = true;
    try {
      cfg = await api.config();
      error = null;
      // auto-open the wizard once when no downloaders are configured
      if (!autoOpened && cfg.downloaders.length === 0) {
        autoOpened = true;
        wizardOpen = true;
      }
    } catch (e) {
      error = e instanceof Error ? e.message : '加载失败';
    } finally {
      loading = false;
    }
  }

  $effect(() => { load(); });

  async function confirmAdopt() {
    if (!adoptTarget) return;
    adopting = true;
    try {
      await api.adopt(adoptTarget.id);
      toasts.ok('已接管该下载器的全部现有种子');
      adoptTarget = null;
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '接管失败');
    } finally {
      adopting = false;
    }
  }
</script>

<PageHeader title="配置" subtitle="站点、下载器与全局偏好设置">
  {#snippet actions()}
    <button class="btn btn-ghost" onclick={() => (wizardOpen = true)}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 3v4M3 5h4M6 17v4M4 19h4M13 3l2.5 6.5L22 12l-6.5 2.5L13 21l-2.5-6.5L4 12l6.5-2.5z"/></svg>
      设置向导
    </button>
    <button class="btn btn-ghost" onclick={load}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-3-6.7M21 3v5h-5"/></svg>
      刷新
    </button>
  {/snippet}
</PageHeader>

{#if loading}
  <div class="space-y-4">
    <div class="skel h-40"></div>
    <div class="skel h-40"></div>
    <div class="skel h-96"></div>
  </div>
{:else if error}
  <div class="panel-flat flex flex-col items-center gap-3 px-6 py-12 text-center">
    <Badge tone="danger" dot>加载错误</Badge>
    <p class="text-sm text-[var(--color-ink-dim)]">{error}</p>
    <button class="btn btn-primary" onclick={load}>重试</button>
  </div>
{:else if cfg}
  <div class="space-y-5">
    <!-- Sites -->
    <section class="panel overflow-hidden">
      <div class="flex items-center justify-between border-b border-[var(--color-line)] px-5 py-4">
        <div class="flex items-center gap-2">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-info)" stroke-width="2"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a15 15 0 0 1 0 18M12 3a15 15 0 0 0 0 18"/></svg>
          <h3 class="text-sm font-bold">站点 · {cfg.sites.length}</h3>
        </div>
        <button class="btn btn-primary btn-xs" onclick={() => (siteForm = { open: true, site: null })}>+ 添加站点</button>
      </div>
      {#if cfg.sites.length === 0}
        <div class="p-5"><EmptyState title="尚未配置站点" hint="添加 PT 站点并填入 API Key 以拉取种子。" /></div>
      {:else}
        <div class="grid gap-3 p-4 sm:grid-cols-2">
          {#each cfg.sites as s (s.id)}
            <div class="panel-flat flex items-center justify-between gap-3 p-4">
              <div class="min-w-0">
                <div class="flex items-center gap-2">
                  <span class="num font-semibold">{s.id}</span>
                  {#if s.enabled}<Badge tone="teal" dot>启用</Badge>{:else}<Badge tone="mute">停用</Badge>{/if}
                </div>
                <div class="num mt-1 flex flex-wrap items-center gap-x-2 text-xs text-[var(--color-ink-faint)]">
                  <span>{s.kind}</span>
                  {#if s.base}<span class="truncate">· {s.base}</span>{/if}
                  <span>· {s.has_key ? '🔑 已配置密钥' : '未配置密钥'}</span>
                </div>
              </div>
              <button class="btn btn-ghost btn-xs shrink-0" onclick={() => (siteForm = { open: true, site: s })}>编辑</button>
            </div>
          {/each}
        </div>
      {/if}
    </section>

    <!-- Downloaders -->
    <section class="panel overflow-hidden">
      <div class="flex items-center justify-between border-b border-[var(--color-line)] px-5 py-4">
        <div class="flex items-center gap-2">
          <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-amber)" stroke-width="2" stroke-linecap="round"><path d="M12 3v12m0 0 4-4m-4 4-4-4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>
          <h3 class="text-sm font-bold">下载器 · {cfg.downloaders.length}</h3>
        </div>
        <button class="btn btn-primary btn-xs" onclick={() => (dlForm = { open: true, dl: null })}>+ 添加下载器</button>
      </div>
      {#if cfg.downloaders.length === 0}
        <div class="p-5"><EmptyState title="尚未配置下载器" hint="添加 qBittorrent 等下载器以管理种子。" /></div>
      {:else}
        <div class="grid gap-3 p-4 lg:grid-cols-2">
          {#each cfg.downloaders as d (d.id)}
            <div class="panel-flat p-4">
              <div class="flex items-start justify-between gap-3">
                <div class="min-w-0">
                  <div class="flex items-center gap-2">
                    <span class="font-semibold">{d.name}</span>
                    {#if d.enabled}<Badge tone="teal" dot>启用</Badge>{:else}<Badge tone="mute">停用</Badge>{/if}
                  </div>
                  <div class="num mt-1 space-y-0.5 text-xs text-[var(--color-ink-faint)]">
                    <div>{d.kind} · {d.id}</div>
                    <div class="truncate">{d.url}</div>
                    <div>{d.username} · {d.has_password ? '🔒 已设密码' : '无密码'}</div>
                  </div>
                </div>
                <button class="btn btn-ghost btn-xs shrink-0" onclick={() => (dlForm = { open: true, dl: d })}>编辑</button>
              </div>
              <div class="mt-3 border-t border-[var(--color-line-soft)] pt-3">
                <button class="btn btn-danger btn-xs w-full" onclick={() => (adoptTarget = d)}>
                  <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M20 6 9 17l-5-5"/></svg>
                  接管全部现有种子
                </button>
              </div>
            </div>
          {/each}
        </div>
      {/if}
    </section>

    <!-- Network / Proxy -->
    <NetworkForm initial={cfg.network} onsaved={(net) => { if (cfg) cfg = { ...cfg, network: net }; }} />

    <!-- Prefs -->
    <PrefsForm initial={cfg.prefs} onsaved={(p) => { if (cfg) cfg = { ...cfg, prefs: p }; }} />
  </div>
{/if}

<SetupWizard open={wizardOpen} onclose={() => (wizardOpen = false)} ondone={load} />

<SiteForm open={siteForm.open} site={siteForm.site} onclose={() => (siteForm = { open: false, site: null })} onsaved={load} />
<DownloaderForm open={dlForm.open} dl={dlForm.dl} onclose={() => (dlForm = { open: false, dl: null })} onsaved={load} />

<Modal open={!!adoptTarget} title="接管全部现有种子？" tone="warn" onclose={() => { if (!adopting) adoptTarget = null; }}>
  {#if adoptTarget}
    <p>该操作会让 autopt <strong class="text-[var(--color-warn)]">扫描并接管「{adoptTarget.name}」下载器中的所有现有种子</strong>，为其打上管理标签并纳入自动养种/回收范围。</p>
    <p class="mt-2 text-xs text-[var(--color-ink-faint)]">接管本身不会删除任何文件；但此后这些种子将受保留规则与回收策略影响。请确认管理范围 (management_scope) 配置正确。</p>
  {/if}
  {#snippet footer()}
    <button class="btn btn-ghost" disabled={adopting} onclick={() => (adoptTarget = null)}>取消</button>
    <button class="btn btn-primary" disabled={adopting} onclick={confirmAdopt}>{adopting ? '接管中…' : '确认接管'}</button>
  {/snippet}
</Modal>
