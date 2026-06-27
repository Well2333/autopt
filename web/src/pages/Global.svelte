<script lang="ts">
  import { api } from '../lib/api';
  import { configStore } from '../lib/config.svelte';
  import type { NetworkConfig, NotifyConfig, NotifySchema, TunnelConfig, RefreshConfig } from '../lib/types';
  import PageHeader from '../components/PageHeader.svelte';
  import Badge from '../components/Badge.svelte';
  import SaveStatus from '../components/SaveStatus.svelte';
  import Field from '../components/Field.svelte';
  import NetworkForm from '../components/NetworkForm.svelte';
  import NotificationsSection from '../components/NotificationsSection.svelte';

  let schema = $state<NotifySchema | null>(null);

  async function load() {
    await configStore.load();
    if (!schema) api.notifySchema().then((s) => (schema = s)).catch(() => {});
  }
  $effect(() => {
    load();
    return () => configStore.flush();
  });

  const cfg = $derived(configStore.cfg);

  function setNetwork(n: NetworkConfig) {
    if (!cfg) return;
    cfg.global.network = n;
    configStore.touch();
  }
  function setNotifications(n: NotifyConfig) {
    if (!cfg) return;
    cfg.global.notifications = n;
    configStore.touch();
  }
  function patchTunnel(p: Partial<TunnelConfig>) {
    if (!cfg) return;
    cfg.global.tunnel = { ...cfg.global.tunnel, ...p };
    configStore.touch();
  }

  let namedToken = $state('');
  function setNamedToken(v: string) {
    namedToken = v;
    patchTunnel({ named_token: v });
  }

  // ---- 数据分级刷新（高级）----
  const REFRESH_DEFAULTS: RefreshConfig = {
    t1_secs: 10, t2_secs: 60, t3_secs: 300, site_secs: 600, ema_window_secs: 60, upload_saturation_pct: 90,
  };
  const refresh = $derived(cfg?.global.refresh ?? REFRESH_DEFAULTS);
  function patchRefresh(p: Partial<RefreshConfig>) {
    if (!cfg) return;
    cfg.global.refresh = { ...(cfg.global.refresh ?? REFRESH_DEFAULTS), ...p };
    configStore.touch();
  }
  const REFRESH_FIELDS: { k: keyof RefreshConfig; l: string; min: number; max: number; hint: string }[] = [
    { k: 't1_secs', l: 'T1 实时（速度/下载中种子）秒', min: 1, max: 60, hint: '高频：上行速度+正在下载的种子。默认 10s。' },
    { k: 't2_secs', l: 'T2 可用空间 秒', min: 10, max: 600, hint: '磁盘可用空间。默认 60s。' },
    { k: 't3_secs', l: 'T3 全部种子列表 秒', min: 60, max: 3600, hint: '全量种子列表（量大）。默认 300s。' },
    { k: 'site_secs', l: '站点数据（魔力）秒', min: 60, max: 3600, hint: 'seeders/官方等站点数据。默认 600s。' },
    { k: 'ema_window_secs', l: '上行平滑时间窗 秒', min: 5, max: 600, hint: '上行速度 EMA 平滑窗，避免抖动误判。默认 60s。' },
    { k: 'upload_saturation_pct', l: '上行饱和阈值 %', min: 50, max: 100, hint: '上行达限速此比例即视为饱和。默认 90。' },
  ];
</script>

<PageHeader title="全局" subtitle="代理网络、通知与 Cloudflare 隧道（基础设施，非养种配置）">
  {#snippet actions()}
    <SaveStatus status={configStore.status} />
    <button class="btn btn-ghost" onclick={load}>
      <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M21 12a9 9 0 1 1-3-6.7M21 3v5h-5"/></svg>
      刷新
    </button>
  {/snippet}
</PageHeader>

{#if configStore.loading}
  <div class="space-y-4">
    <div class="skel h-40"></div>
    <div class="skel h-64"></div>
    <div class="skel h-40"></div>
  </div>
{:else if configStore.error}
  <div class="panel-flat flex flex-col items-center gap-3 px-6 py-12 text-center">
    <Badge tone="danger" dot>加载错误</Badge>
    <p class="text-sm text-[var(--color-ink-dim)]">{configStore.error}</p>
    <button class="btn btn-primary" onclick={load}>重试</button>
  </div>
{:else if cfg}
  <div class="space-y-5">
    <!-- network -->
    <NetworkForm net={cfg.global.network} onchange={setNetwork} />

    <!-- notifications -->
    <NotificationsSection
      notifications={cfg.global.notifications}
      {schema}
      onchange={setNotifications}
      onsavenow={() => configStore.saveNow()}
    />

    <!-- cloudflare tunnel -->
    <section class="panel overflow-hidden">
      <div class="flex items-center gap-2 border-b border-[var(--color-line)] px-5 py-4">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-teal)" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17 18a4 4 0 0 0 0-8 6 6 0 0 0-11.6-1.5A4 4 0 0 0 6 18z"/></svg>
        <h3 class="text-sm font-bold">Cloudflare 隧道</h3>
      </div>
      <div class="space-y-4 p-5">
        <p class="text-xs leading-relaxed text-[var(--color-ink-faint)]">
          配置命名隧道（Named Tunnel）后，远程访问将使用固定域名；未配置时回退到临时的 trycloudflare 链接（由 Telegram <code class="num text-[var(--color-amber)]">/tunnel</code> 生成）。
        </p>
        <Field label="命名主机名 named_hostname" hint="如 autopt.example.com；留空=仅用临时 trycloudflare 链接。">
          <input class="field" value={cfg.global.tunnel.named_hostname} oninput={(e) => patchTunnel({ named_hostname: (e.currentTarget as HTMLInputElement).value })} placeholder="autopt.example.com" />
        </Field>
        <Field label="命名隧道令牌 named_token" hint={cfg.global.tunnel.has_named_token ? '已设置，留空保持不变。' : 'Cloudflare Tunnel 令牌，加密保存。'}>
          <input class="field" type="password" value={namedToken} oninput={(e) => setNamedToken((e.currentTarget as HTMLInputElement).value)} placeholder={cfg.global.tunnel.has_named_token ? '已设置（留空不变）' : '粘贴 Tunnel Token'} />
        </Field>
      </div>
    </section>

    <!-- 数据分级刷新（高级）-->
    <section class="panel overflow-hidden">
      <div class="flex items-center gap-2 border-b border-[var(--color-line)] px-5 py-4">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-violet)" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M23 4v6h-6M1 20v-6h6M3.5 9a9 9 0 0 1 14.9-3.4L23 10M1 14l4.6 4.4A9 9 0 0 0 20.5 15"/></svg>
        <h3 class="text-sm font-bold">数据刷新（高级）</h3>
      </div>
      <div class="space-y-4 p-5">
        <p class="text-xs leading-relaxed text-[var(--color-ink-faint)]">
          下载器/站点数据分级刷新频率（全局默认）。小而急的高频刷、大而缓的低频刷；上行饱和判断用平滑后的上行速度。
        </p>
        <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
          {#each REFRESH_FIELDS as f (f.k)}
            <Field label={f.l} hint={f.hint}>
              <input class="field" type="number" min={f.min} max={f.max} step="1"
                value={refresh[f.k]}
                oninput={(e) => patchRefresh({ [f.k]: Math.max(f.min, Math.min(f.max, Math.round(+(e.currentTarget as HTMLInputElement).value))) })} />
            </Field>
          {/each}
        </div>
      </div>
    </section>
  </div>
{/if}
