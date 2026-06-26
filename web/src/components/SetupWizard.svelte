<script lang="ts">
  import { api, ApiError } from '../lib/api';
  import type { Prefs, ScopeMode } from '../lib/types';
  import { toasts } from '../lib/events.svelte';
  import { bytesToBigUnit, bigUnitToBytes } from '../lib/format';
  import Field from './Field.svelte';
  import Toggle from './Toggle.svelte';

  interface Props { open: boolean; onclose: () => void; ondone: () => void; }
  let { open, onclose, ondone }: Props = $props();

  // ---- step state ----
  let step = $state(0); // 0..4
  const TOTAL = 5;
  const STEP_LABELS = ['欢迎', '下载器', '站点', '关键设置', '完成'];

  // step 2: downloader
  let dlKind = $state('qbittorrent');
  let dlId = $state('');
  let dlName = $state('');
  let dlUrl = $state('');
  let dlUser = $state('');
  let dlPass = $state('');
  let dlAdded = $state(false);
  let dlBusy = $state(false);

  // step 3: site
  let apiKey = $state('');
  let siteAdded = $state(false);
  let siteBusy = $state(false);

  // step 4: key prefs
  let capValue = $state<number | null>(null);
  let capUnit = $state<'GiB' | 'TiB'>('GiB');
  let scopeMode = $state<ScopeMode>('by_tag');
  let autoDownload = $state(true);
  let reclaimLive = $state(false);
  let finishBusy = $state(false);

  let lastOpen = $state(false);
  $effect(() => {
    if (open && !lastOpen) {
      // reset on (re)open
      step = 0;
      dlKind = 'qbittorrent';
      dlId = '';
      dlName = '';
      dlUrl = '';
      dlUser = '';
      dlPass = '';
      dlAdded = false;
      apiKey = '';
      siteAdded = false;
      capValue = null;
      capUnit = 'GiB';
      scopeMode = 'by_tag';
      autoDownload = true;
      reclaimLive = false;
    }
    lastOpen = open;
  });

  const SCOPE_OPTS: { v: ScopeMode; l: string }[] = [
    { v: 'by_tag', l: '按标签（推荐）' },
    { v: 'by_path', l: '按路径' },
    { v: 'by_tag_and_path', l: '标签+路径' },
    { v: 'off', l: '关闭（危险）' },
  ];

  function onkey(e: KeyboardEvent) {
    if (e.key === 'Escape') onclose();
  }
  function portal(node: HTMLElement) {
    document.body.appendChild(node);
    return { destroy: () => node.remove() };
  }

  // ---- step 2: create downloader on 下一步 ----
  async function submitDownloader(): Promise<boolean> {
    const id = dlId.trim();
    const url = dlUrl.trim();
    if (!id || !url) {
      toasts.err('请填写名称(标识) 与地址');
      return false;
    }
    dlBusy = true;
    try {
      await api.saveDownloader({
        id,
        kind: dlKind.trim(),
        name: dlName.trim() || id,
        url,
        username: dlUser.trim(),
        password: dlPass.trim() || undefined,
        enabled: true,
      });
      dlAdded = true;
      toasts.ok('下载器已添加');
      return true;
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '添加下载器失败');
      return false;
    } finally {
      dlBusy = false;
    }
  }

  // ---- step 3: create site on 下一步 ----
  async function submitSite(): Promise<boolean> {
    const key = apiKey.trim();
    if (!key) return true; // skippable — nothing to do
    siteBusy = true;
    try {
      await api.saveSite({ id: 'mteam', kind: 'mteam', api_key: key, enabled: true });
      siteAdded = true;
      toasts.ok('站点 m-team 已添加');
      return true;
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '添加站点失败');
      return false;
    } finally {
      siteBusy = false;
    }
  }

  // ---- step 4: merge & save prefs on 完成 ----
  async function submitPrefs(): Promise<boolean> {
    finishBusy = true;
    try {
      const cfg = await api.config();
      const prefs = structuredClone(cfg.prefs) as Prefs;
      prefs.capacity_cap = bigUnitToBytes(capValue, capUnit);
      prefs.management_scope = { ...prefs.management_scope, mode: scopeMode };
      prefs.auto_download = autoDownload;
      prefs.reclaim_mode = reclaimLive ? 'live' : 'dry_run';
      await api.savePrefs(prefs);
      toasts.ok('关键设置已保存');
      return true;
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '保存设置失败');
      return false;
    } finally {
      finishBusy = false;
    }
  }

  const busy = $derived(dlBusy || siteBusy || finishBusy);

  async function next() {
    if (step === 1) {
      // downloader required unless already added
      if (!dlAdded) {
        const ok = await submitDownloader();
        if (!ok) return;
      }
    } else if (step === 2) {
      if (!siteAdded) {
        const ok = await submitSite();
        if (!ok) return;
      }
    } else if (step === 3) {
      const ok = await submitPrefs();
      if (!ok) return;
    }
    if (step < TOTAL - 1) step += 1;
  }

  function prev() {
    if (step > 0) step -= 1;
  }

  function skip() {
    // step 3 (site) is skippable; advance without creating
    if (step < TOTAL - 1) step += 1;
  }

  function finishWizard() {
    ondone();
    onclose();
  }
</script>

<svelte:window onkeydown={open ? onkey : null} />

{#if open}
  <div
    use:portal
    class="fixed inset-0 z-[100] flex items-center justify-center p-4"
    role="dialog"
    aria-modal="true"
    aria-label="首次设置向导"
  >
    <button class="absolute inset-0 bg-black/65 backdrop-blur-sm" aria-label="关闭" onclick={onclose}></button>
    <div class="panel scale-in relative flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden shadow-2xl" style="border-top: 3px solid var(--color-amber);">
      <!-- header + progress -->
      <header class="px-5 pt-4">
        <div class="flex items-center justify-between">
          <h3 class="text-base font-bold tracking-tight">首次设置向导</h3>
          <button class="btn btn-ghost btn-xs" onclick={onclose} aria-label="关闭">✕</button>
        </div>
        <div class="mt-3 flex items-center gap-1.5">
          {#each STEP_LABELS as lbl, i (lbl)}
            <div class="flex flex-1 flex-col items-center gap-1">
              <div class="h-1 w-full rounded-full transition-colors" style="background:{i <= step ? 'var(--color-amber)' : 'var(--color-line)'};"></div>
              <span class="text-[0.62rem] {i === step ? 'font-bold text-[var(--color-amber)]' : 'text-[var(--color-ink-faint)]'}">{lbl}</span>
            </div>
          {/each}
        </div>
      </header>

      <!-- body -->
      <div class="hairline mt-3 flex-1 overflow-y-auto px-5 py-5 text-sm leading-relaxed text-[var(--color-ink-dim)]">
        {#if step === 0}
          <div class="space-y-3">
            <h4 class="text-base font-bold text-[var(--color-ink)]">欢迎使用 autopt</h4>
            <p>autopt 是一个 PT 养种自动化工具：它会按你的规则从站点自动拉取高价值种子加入下载器，持续做种攒上传量与魔力值，并在空间紧张时按策略智能回收（删种）低价值种子。本向导将带你完成最关键的几步配置——添加下载器、站点与核心策略。</p>
            <p class="text-xs text-[var(--color-ink-faint)]">每步都可在「配置」页面随时修改。点击「下一步」开始。</p>
          </div>
        {:else if step === 1}
          <div class="space-y-4">
            <p class="text-xs text-[var(--color-ink-faint)]">添加一个 qBittorrent 或 Transmission 下载器，autopt 通过它加种与做种。{#if dlAdded}<span class="text-[var(--color-teal)]">（已添加，可直接下一步）</span>{/if}</p>
            <div class="grid grid-cols-2 gap-3">
              <Field label="类型 (kind)" hint="qbittorrent 或 transmission">
                <select class="field" bind:value={dlKind}>
                  <option value="qbittorrent">qBittorrent</option>
                  <option value="transmission">Transmission</option>
                </select>
              </Field>
              <Field label="名称 (id/name)" hint="唯一标识，也作显示名">
                <input class="field" bind:value={dlId} placeholder="qbit" />
              </Field>
            </div>
            <Field label="显示名 (可选)" hint="留空则用上面的标识">
              <input class="field" bind:value={dlName} placeholder="主下载器" />
            </Field>
            <Field label="地址 (url)" hint="Web 面板 / RPC 地址，如 http://127.0.0.1:8080/">
              <input class="field" bind:value={dlUrl} placeholder="http://127.0.0.1:8080/" />
            </Field>
            <div class="grid grid-cols-2 gap-3">
              <Field label="用户名"><input class="field" bind:value={dlUser} placeholder="admin" /></Field>
              <Field label="密码"><input class="field" type="password" bind:value={dlPass} placeholder="" /></Field>
            </div>
          </div>
        {:else if step === 2}
          <div class="space-y-4">
            <p class="text-xs text-[var(--color-ink-faint)]">填入 m-team 的 API 密钥以拉取种子。此步可跳过，稍后在「配置」页添加。{#if siteAdded}<span class="text-[var(--color-teal)]">（已添加）</span>{/if}</p>
            <Field label="m-team API 密钥 (api_key)" hint="在 m-team 网站「控制台 / 实验室 / Token」处生成；加密保存。">
              <input class="field" type="password" bind:value={apiKey} placeholder="粘贴 API Key" />
            </Field>
            <p class="text-[0.7rem] text-[var(--color-ink-faint)]">提示：登录 m-team → 个人页 → 实验室（Laboratory）→ API 密钥，创建后复制粘贴到此处。</p>
          </div>
        {:else if step === 3}
          <div class="space-y-4">
            <p class="text-xs text-[var(--color-ink-faint)]">只配置最关键的几项，其余保持默认，之后都可在「配置」页调整。</p>
            <Field label="空间上限 capacity_cap" hint={capValue == null ? 'autopt 最多占用的磁盘空间；留空=不限制。' : 'autopt 最多占用的磁盘空间。'}>
              <div class="flex gap-2">
                <input class="field" type="number" min="0" step="0.1" placeholder="无限制" bind:value={capValue} />
                <select class="field !w-24" bind:value={capUnit}>
                  <option value="GiB">GiB</option>
                  <option value="TiB">TiB</option>
                </select>
              </div>
            </Field>
            <Field label="管理范围 management_scope" hint="「按标签」最安全：只管 autopt 自己打标签的种子，与手动种子隔离（默认）。">
              <select class="field" bind:value={scopeMode}>
                {#each SCOPE_OPTS as o (o.v)}<option value={o.v}>{o.l}</option>{/each}
              </select>
            </Field>
            <div class="flex items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
              <div>
                <div class="text-sm font-semibold text-[var(--color-ink)]">自动下载 auto_download</div>
                <div class="text-xs text-[var(--color-ink-faint)]">命中准入规则即自动加种——autopt 的核心功能，建议开启。</div>
              </div>
              <Toggle checked={autoDownload} onchange={(v) => (autoDownload = v)} />
            </div>
            <div class="flex items-center justify-between rounded-lg border p-3.5" style="border-color:{reclaimLive ? 'rgba(240,86,106,0.4)' : 'var(--color-line)'};background:{reclaimLive ? 'rgba(240,86,106,0.06)' : 'transparent'};">
              <div>
                <div class="text-sm font-semibold text-[var(--color-ink)]">回收方式 reclaim_mode</div>
                <div class="text-xs text-[var(--color-ink-faint)]">默认「仅模拟（不删除）」最安全；「实际删除」会真删种子与磁盘文件，有风险。</div>
              </div>
              <Toggle checked={reclaimLive} danger onchange={(v) => (reclaimLive = v)} label={reclaimLive ? '实际删除' : '仅模拟'} />
            </div>
            {#if reclaimLive}<p class="text-[0.7rem] text-[var(--color-danger)]">⚠ 已选实际删除，请确认保留规则正确无误。</p>{/if}
          </div>
        {:else}
          <div class="space-y-3">
            <div class="flex items-center gap-2">
              <svg viewBox="0 0 24 24" width="22" height="22" fill="none" stroke="var(--color-teal)" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>
              <h4 class="text-base font-bold text-[var(--color-ink)]">配置完成</h4>
            </div>
            <ul class="space-y-1.5 text-xs text-[var(--color-ink-faint)]">
              <li>· 下载器：{dlAdded ? `已添加「${dlName.trim() || dlId.trim()}」` : '未添加'}</li>
              <li>· 站点：{siteAdded ? '已添加 m-team' : '未添加（可稍后在配置页添加）'}</li>
              <li>· 自动下载：{autoDownload ? '开启' : '关闭'}</li>
              <li>· 回收方式：{reclaimLive ? '实际删除' : '仅模拟（不删除）'}</li>
              <li>· 管理范围：{SCOPE_OPTS.find((o) => o.v === scopeMode)?.l ?? scopeMode}</li>
            </ul>
            <p class="text-xs text-[var(--color-ink-dim)]">你可以前往「规则」页面调整准入/保留规则，或在「配置」页面微调全部偏好。祝养种愉快！</p>
          </div>
        {/if}
      </div>

      <!-- footer -->
      <footer class="hairline flex items-center justify-between gap-2 bg-[var(--color-void)]/40 px-5 py-3.5">
        <div>
          {#if step > 0 && step < TOTAL - 1}
            <button class="btn btn-ghost" disabled={busy} onclick={prev}>上一步</button>
          {/if}
        </div>
        <div class="flex items-center gap-2">
          {#if step === 2}
            <button class="btn btn-ghost" disabled={busy} onclick={skip}>跳过</button>
          {/if}
          {#if step < TOTAL - 1}
            <button class="btn btn-primary" disabled={busy} onclick={next}>
              {#if busy}处理中…{:else if step === 3}完成{:else}下一步{/if}
            </button>
          {:else}
            <button class="btn btn-primary" onclick={finishWizard}>关闭</button>
          {/if}
        </div>
      </footer>
    </div>
  </div>
{/if}
