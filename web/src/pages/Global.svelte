<script lang="ts">
  import { api } from '../lib/api';
  import { configStore } from '../lib/config.svelte';
  import type { NetworkConfig, NotifyConfig, NotifySchema, TunnelConfig, RefreshConfig, SiteTypeCfg } from '../lib/types';
  import PageHeader from '../components/PageHeader.svelte';
  import Badge from '../components/Badge.svelte';
  import SaveStatus from '../components/SaveStatus.svelte';
  import Field from '../components/Field.svelte';
  import NetworkForm from '../components/NetworkForm.svelte';
  import NotificationsSection from '../components/NotificationsSection.svelte';
  import SiteTypesSection from '../components/SiteTypesSection.svelte';
  import Collapsible from '../components/Collapsible.svelte';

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
  function patchSiteType(i: number, p: Partial<SiteTypeCfg>) {
    if (!cfg) return;
    cfg.site_types[i] = { ...cfg.site_types[i], ...p };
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

  // ---- 分类折叠 + 搜索 ----
  type CatId = 'network' | 'notify' | 'tunnel' | 'refresh' | 'sitetypes';
  interface Cat { id: CatId; title: string; subtitle: string; icon: string; color: string; keywords: string; }
  const CATS: Cat[] = [
    { id: 'network', title: '网络与代理', subtitle: '出站代理 URL 与生效范围', color: 'var(--color-info)',
      icon: 'M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20M2 12h20M12 2a15 15 0 0 1 0 20M12 2a15 15 0 0 0 0 20',
      keywords: '网络 代理 proxy socks http 出站 scope 范围 ip' },
    { id: 'notify', title: '通知', subtitle: '渠道、事件规则、级别与定期摘要', color: 'var(--color-amber)',
      icon: 'M12 2a6 6 0 0 0-6 6c0 4-1.5 5.5-2.5 6.5C3 15 3 16 4 16h16c1 0 1-1 .5-1.5C19.5 13.5 18 12 18 8a6 6 0 0 0-6-6z',
      keywords: '通知 notify telegram bark ntfy webhook smtp 邮件 渠道 事件 摘要 级别 severity 推送' },
    { id: 'tunnel', title: 'Cloudflare 隧道', subtitle: '命名隧道 / 远程访问域名', color: 'var(--color-teal)',
      icon: 'M17 18a4 4 0 0 0 0-8 6 6 0 0 0-11.6-1.5A4 4 0 0 0 6 18z',
      keywords: 'cloudflare tunnel 隧道 远程 域名 named token trycloudflare 访问' },
    { id: 'refresh', title: '数据刷新（高级）', subtitle: '下载器/站点数据分级刷新频率', color: 'var(--color-violet)',
      icon: 'M23 4v6h-6M1 20v-6h6M3.5 9a9 9 0 0 1 14.9-3.4L23 10M1 14l4.6 4.4A9 9 0 0 0 20.5 15',
      keywords: '刷新 refresh t1 t2 t3 缓存 上行 饱和 ema 平滑 频率 间隔 saturation' },
    { id: 'sitetypes', title: '站点类型默认', subtitle: '每种站点的默认调度与 HnR（账号可覆盖）', color: 'var(--color-info)',
      icon: 'M4 4h16v6H4zM4 14h16v6H4z',
      keywords: '站点 类型 site type mteam cron 调度 扫描 回收 监控 hnr 做种 成人 adult api 基址 代理' },
  ];

  let query = $state('');
  let openMap = $state<Record<string, boolean>>({});
  const q = $derived(query.trim().toLowerCase());
  function matches(c: Cat): boolean {
    if (!q) return true;
    return (c.title + ' ' + c.subtitle + ' ' + c.keywords).toLowerCase().includes(q);
  }
  // 搜索时强制展开命中项；否则用手动开关状态（默认折叠）。
  function isOpen(id: CatId): boolean {
    return q ? true : (openMap[id] ?? false);
  }
  function toggle(id: CatId) {
    openMap = { ...openMap, [id]: !(openMap[id] ?? false) };
  }
  const visibleCats = $derived(CATS.filter(matches));
</script>

<PageHeader title="全局" subtitle="代理网络、通知、隧道、数据刷新与站点类型默认（基础设施 + 站点级默认）">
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
    <div class="skel h-14"></div>
    <div class="skel h-14"></div>
    <div class="skel h-14"></div>
  </div>
{:else if configStore.error}
  <div class="panel-flat flex flex-col items-center gap-3 px-6 py-12 text-center">
    <Badge tone="danger" dot>加载错误</Badge>
    <p class="text-sm text-[var(--color-ink-dim)]">{configStore.error}</p>
    <button class="btn btn-primary" onclick={load}>重试</button>
  </div>
{:else if cfg}
  <!-- 搜索框 -->
  <div class="relative mb-5">
    <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-ink-faint)" stroke-width="2" stroke-linecap="round" class="pointer-events-none absolute left-3.5 top-1/2 -translate-y-1/2"><circle cx="11" cy="11" r="7"/><path d="M21 21l-4.3-4.3"/></svg>
    <input
      class="field !pl-10"
      placeholder="搜索设置（如「代理」「telegram」「上行饱和」「cron」…）"
      bind:value={query}
    />
    {#if query}
      <button class="absolute right-3 top-1/2 -translate-y-1/2 text-[var(--color-ink-faint)] hover:text-[var(--color-ink)]" aria-label="清除搜索" onclick={() => (query = '')}>
        <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round"><path d="M18 6 6 18M6 6l12 12"/></svg>
      </button>
    {/if}
  </div>

  {#if visibleCats.length === 0}
    <div class="panel-flat px-6 py-10 text-center text-sm text-[var(--color-ink-dim)]">没有匹配「{query}」的设置项。</div>
  {:else}
    <div class="space-y-4">
      {#each visibleCats as c (c.id)}
        <Collapsible title={c.title} subtitle={c.subtitle} icon={c.icon} iconColor={c.color} open={isOpen(c.id)} ontoggle={() => toggle(c.id)}>
          {#if c.id === 'network'}
            <div class="p-4"><NetworkForm net={cfg.global.network} onchange={setNetwork} /></div>
          {:else if c.id === 'notify'}
            <div class="p-4">
              <NotificationsSection
                notifications={cfg.global.notifications}
                {schema}
                onchange={setNotifications}
                onsavenow={() => configStore.saveNow()}
              />
            </div>
          {:else if c.id === 'tunnel'}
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
          {:else if c.id === 'refresh'}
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
          {:else if c.id === 'sitetypes'}
            <div class="p-5">
              <SiteTypesSection siteTypes={cfg.site_types} onpatch={patchSiteType} />
            </div>
          {/if}
        </Collapsible>
      {/each}
    </div>
  {/if}
{/if}
