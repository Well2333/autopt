<script lang="ts">
  import { api } from '../lib/api';
  import { configStore } from '../lib/config.svelte';
  import type { NetworkConfig, NotifyConfig, NotifySchema, TunnelConfig, RefreshConfig, SiteTypeCfg, TelemetryConfig, TelemetryProbeResult } from '../lib/types';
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

  // ---- 匿名遥测（opt-in，默认关）----
  const TELEMETRY_DEFAULT: TelemetryConfig = { enabled: false, region: 'auto' };
  const telemetry = $derived(cfg?.global.telemetry ?? TELEMETRY_DEFAULT);
  function patchTelemetry(p: Partial<TelemetryConfig>) {
    if (!cfg) return;
    cfg.global.telemetry = { ...(cfg.global.telemetry ?? TELEMETRY_DEFAULT), ...p };
    configStore.touch();
  }
  let probing = $state(false);
  let probeResult = $state<TelemetryProbeResult | null>(null);
  let probeErr = $state<string | null>(null);
  async function runProbe() {
    if (probing) return;
    probing = true; probeErr = null;
    try {
      probeResult = await api.telemetryProbe();
    } catch (e) {
      probeErr = e instanceof Error ? e.message : '探测失败';
    } finally {
      probing = false;
    }
  }
  let testing = $state(false);
  let testMsg = $state<string | null>(null);
  let telStatus = $state<{ can_pull: boolean; last_upload_ts: number } | null>(null);
  async function loadStatus() {
    try { telStatus = await api.telemetryStatus(); } catch { /* ignore */ }
  }
  async function sendTest() {
    if (testing) return;
    testing = true; testMsg = null;
    try {
      const r = await api.telemetryTest();
      testMsg = r.ok ? `已发送测试事件到 ${r.endpoint}（去 PostHog 项目里确认收到）` : `失败：${r.error ?? '未知'}`;
      await loadStatus();
    } catch (e) {
      testMsg = '失败：' + (e instanceof Error ? e.message : '请求错误');
    } finally {
      testing = false;
    }
  }
  $effect(() => { loadStatus(); });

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
  type CatId = 'network' | 'notify' | 'tunnel' | 'refresh' | 'sitetypes' | 'telemetry';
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
    { id: 'telemetry', title: '匿名遥测与云端调参（实验）', subtitle: '默认关；开启后匿名上报特征、可拉取云端调教参数', color: 'var(--color-teal)',
      icon: 'M4 12a8 8 0 0 1 16 0M7 12a5 5 0 0 1 10 0M12 12v0M2 12h1M21 12h1',
      keywords: 'telemetry 遥测 匿名 隐私 posthog 云端 参数 调参 数据 上报 opt-in eu us 可达性 region' },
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
          {:else if c.id === 'telemetry'}
            <div class="space-y-4 p-5">
              <p class="text-xs leading-relaxed text-[var(--color-ink-faint)]">
                可选的匿名遥测：开启后会把<b>匿名化、非隐私</b>的特征（体积/做种数/下载数/折扣/free 窗口/实测上行/魔力增量等）
                上报到 PostHog Cloud，用于长期数据分析，并让你能拉取<b>云端调教后的参数组合</b>；
                <b>不会</b>上传站点用户名/IP/凭据/种子名。<b>默认关闭，未开启绝不外发</b>；关闭时仅在本地积累、用当前固定权重。
                双区(EU/US)按可达性择优；遥测走「网络」里配置的代理（需在代理范围勾选 telemetry）。
              </p>

              <div class="flex items-center justify-between rounded-lg border p-3.5" style="border-color:{telemetry.enabled ? 'rgba(52,211,181,0.35)' : 'var(--color-line)'};background:{telemetry.enabled ? 'rgba(52,211,181,0.05)' : 'transparent'};">
                <div><div class="text-sm font-semibold">启用匿名遥测 (enabled)</div><div class="text-xs text-[var(--color-ink-faint)]">默认关。开启即同意上报上述匿名特征。</div></div>
                <input type="checkbox" class="h-5 w-9 accent-[var(--color-teal)]" checked={telemetry.enabled} onchange={(e) => patchTelemetry({ enabled: (e.currentTarget as HTMLInputElement).checked })} />
              </div>

              <Field label="区域偏好 region" hint="auto=按可达性/延迟自动择优；也可固定 EU 或 US。">
                <select class="field" value={telemetry.region} onchange={(e) => patchTelemetry({ region: (e.currentTarget as HTMLSelectElement).value })}>
                  <option value="auto">auto（自动择优）</option>
                  <option value="eu">EU（欧盟·法兰克福）</option>
                  <option value="us">US（美国）</option>
                </select>
              </Field>

              <div class="rounded-lg border border-[var(--color-line)] p-3.5">
                <div class="flex items-center justify-between">
                  <div class="text-sm font-semibold">可达性自检</div>
                  <button class="btn btn-ghost btn-xs" disabled={probing} onclick={runProbe}>{probing ? '探测中…' : '测试可达性'}</button>
                </div>
                <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">仅对公共端点做 HTTP 探测（不发送任何遥测数据），用于确认大陆可达性并择优。</p>
                {#if probeErr}
                  <p class="mt-2 text-xs text-[var(--color-danger)]">{probeErr}</p>
                {/if}
                {#if probeResult}
                  <div class="mt-2 space-y-1.5">
                    {#each probeResult.probes as p (p.region)}
                      <div class="flex items-center justify-between rounded border border-[var(--color-line-soft)] px-3 py-2 text-xs">
                        <span class="num font-semibold">{p.region.toUpperCase()} · {p.host.replace('https://','')}</span>
                        <span class="num">
                          {#if p.ok}
                            <span class="text-[var(--color-teal)]">可达</span> · code {p.code} · {p.latency_ms}ms
                          {:else}
                            <span class="text-[var(--color-danger)]">不可达 / 超时</span>
                          {/if}
                        </span>
                      </div>
                    {/each}
                    <p class="text-[0.7rem] text-[var(--color-ink-faint)]">
                      择优：{probeResult.best ? probeResult.best.toUpperCase() : '两区均不可达（可在「网络」配置代理后重试）'}
                    </p>
                  </div>
                {/if}
              </div>

              <div class="rounded-lg border border-[var(--color-line)] p-3.5">
                <div class="flex items-center justify-between">
                  <div class="text-sm font-semibold">上报自检</div>
                  <button class="btn btn-ghost btn-xs" disabled={testing} onclick={sendTest}>{testing ? '发送中…' : '发送测试事件'}</button>
                </div>
                <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">向当前应选区发送一条合成测试事件，验证 key/网络是否打通（需构建/运行时已注入 PostHog 写入 key）。</p>
                {#if testMsg}<p class="mt-2 text-xs text-[var(--color-ink-dim)]">{testMsg}</p>{/if}
              </div>

              {#if telStatus}
                <div class="rounded-lg border border-[var(--color-line)] p-3.5 text-xs">
                  <div class="flex items-center justify-between">
                    <span class="font-semibold">云端参数资格</span>
                    {#if telStatus.can_pull}
                      <span class="text-[var(--color-teal)]">可拉取（最近 3 天内有有效上报）</span>
                    {:else}
                      <span class="text-[var(--color-ink-faint)]">暂不可（需最近 3 天内有有效上报）</span>
                    {/if}
                  </div>
                  <p class="mt-1 text-[0.7rem] text-[var(--color-ink-faint)]">
                    资格取决于「是否持续贡献数据」而非开关——参与并上报者才享云端调优参数。
                    {#if telStatus.last_upload_ts > 0}上次成功上报：{new Date(telStatus.last_upload_ts * 1000).toLocaleString()}。{/if}
                  </p>
                </div>
              {/if}
            </div>
          {/if}
        </Collapsible>
      {/each}
    </div>
  {/if}
{/if}
