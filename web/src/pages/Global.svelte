<script lang="ts">
  import { api } from '../lib/api';
  import { configStore } from '../lib/config.svelte';
  import { toasts } from '../lib/events.svelte';
  import type { NetworkConfig, NetworkScopes, NotifyConfig, NotifySchema, TunnelConfig, RefreshConfig, SiteTypeCfg, ObservationConfig, LoggingConfig, UpdateConfig } from '../lib/types';
  import PageHeader from '../components/PageHeader.svelte';
  import Badge from '../components/Badge.svelte';
  import SaveStatus from '../components/SaveStatus.svelte';
  import Field from '../components/Field.svelte';
  import Toggle from '../components/Toggle.svelte';
  import NetworkForm from '../components/NetworkForm.svelte';
  import NotificationsSection from '../components/NotificationsSection.svelte';
  import SiteTypesSection from '../components/SiteTypesSection.svelte';
  import CronPreset from '../components/CronPreset.svelte';
  import Collapsible from '../components/Collapsible.svelte';

  // 新增调度 cron 默认值（与后端一致）。
  const PROFILE_CRON_DEFAULT = '0 */5 * * * *';
  const SAMPLE_CRON_DEFAULT = '0 0 * * * *';
  const CHECK_CRON_DEFAULT = '0 0 */6 * * *';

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
  // 渠道类代理开关（就近放在各渠道卡片上）——数据仍写全局 network.scopes。
  function setChannelScope(kind: keyof NetworkScopes, on: boolean) {
    if (!cfg) return;
    cfg.global.network = { ...cfg.global.network, scopes: { ...cfg.global.network.scopes, [kind]: on } };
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
    dashboard_speed_windows_secs: [10, 300, 3600], profile_cron: PROFILE_CRON_DEFAULT,
  };
  // 主页均速三档窗口标签（默认 T1 / 5分钟 / 1小时）。
  const SPEED_WIN_LABELS = ['主页均速·档1 秒 (默认 T1)', '主页均速·档2 秒 (默认 5分钟)', '主页均速·档3 秒 (默认 1小时)'];
  function patchSpeedWin(i: number, val: number) {
    if (!cfg) return;
    const cur = [...(cfg.global.refresh?.dashboard_speed_windows_secs ?? [10, 300, 3600])];
    const t1 = cfg.global.refresh?.t1_secs ?? 10;
    cur[i] = Math.max(t1, Math.min(3600, Math.round(val))); // 下限 = T1（后端亦强制）
    patchRefresh({ dashboard_speed_windows_secs: cur });
  }
  const refresh = $derived(cfg?.global.refresh ?? REFRESH_DEFAULTS);
  function patchRefresh(p: Partial<RefreshConfig>) {
    if (!cfg) return;
    cfg.global.refresh = { ...(cfg.global.refresh ?? REFRESH_DEFAULTS), ...p };
    configStore.touch();
  }
  // ---- 实验功能 · 本地观测 ----
  const OBS_DEFAULTS: ObservationConfig = { enabled: false, sample_cron: SAMPLE_CRON_DEFAULT };
  const observation = $derived(cfg?.global.observation ?? OBS_DEFAULTS);
  function patchObservation(p: Partial<ObservationConfig>) {
    if (!cfg) return;
    cfg.global.observation = { ...(cfg.global.observation ?? OBS_DEFAULTS), ...p };
    configStore.touch();
  }

  // ---- 日志 ----
  const LOG_DEFAULTS: LoggingConfig = {
    level: 'info', keep_files: 7, compression: 'xz', xz_level: 6, timezone: 'local',
  };
  const logging = $derived(cfg?.global.logging ?? LOG_DEFAULTS);
  function patchLogging(p: Partial<LoggingConfig>) {
    if (!cfg) return;
    cfg.global.logging = { ...(cfg.global.logging ?? LOG_DEFAULTS), ...p };
    configStore.touch();
  }
  const LOG_LEVELS = ['error', 'warn', 'info', 'debug', 'trace'];
  const LOG_COMPRESSIONS = ['xz', 'gzip', 'none'];

  // ---- 更新 ----
  const UPDATE_DEFAULTS: UpdateConfig = { auto_check: false, check_cron: CHECK_CRON_DEFAULT };
  const update = $derived(cfg?.global.update ?? UPDATE_DEFAULTS);
  function patchUpdate(p: Partial<UpdateConfig>) {
    if (!cfg) return;
    cfg.global.update = { ...(cfg.global.update ?? UPDATE_DEFAULTS), ...p };
    configStore.touch();
  }
  let checkingUpdate = $state(false);
  async function checkUpdateNow() {
    if (checkingUpdate) return;
    checkingUpdate = true;
    try {
      const u = await api.updateCheck();
      if (u.error) toasts.err(`检测失败：${u.error}`);
      else if (u.available) toasts.ok(`发现新版本：当前 v${u.current} → 最新 v${u.latest ?? '?'}`);
      else toasts.info(`已是最新版本（v${u.current}）`);
    } catch {
      toasts.err('检测更新失败');
    } finally {
      checkingUpdate = false;
    }
  }

  const REFRESH_FIELDS: { k: keyof RefreshConfig; l: string; min: number; max: number; hint: string }[] = [
    { k: 't1_secs', l: 'T1 实时（速度/下载中种子）秒', min: 1, max: 60, hint: '高频：上行速度+正在下载的种子。默认 10s。' },
    { k: 't2_secs', l: 'T2 可用空间 秒', min: 10, max: 600, hint: '磁盘可用空间。默认 60s。' },
    { k: 't3_secs', l: 'T3 全部种子列表 秒', min: 60, max: 3600, hint: '全量种子列表（量大）。默认 300s。' },
    { k: 'site_secs', l: '站点数据（魔力）秒', min: 60, max: 3600, hint: 'seeders/官方等站点数据。默认 600s。' },
    { k: 'ema_window_secs', l: '上行平滑时间窗 秒', min: 5, max: 600, hint: '上行速度的平滑时间窗，避免瞬时抖动误判。默认 60s。' },
    { k: 'upload_saturation_pct', l: '上行饱和阈值 %', min: 50, max: 100, hint: '上行达限速此比例即视为饱和。默认 90。' },
  ];

  // ---- 分类折叠 + 搜索 ----
  type CatId = 'network' | 'notify' | 'tunnel' | 'refresh' | 'sitetypes' | 'observation' | 'logging' | 'update';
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
    { id: 'sitetypes', title: '站点类型默认', subtitle: '每种站点的默认调度、HnR、全站限免窗口（账号可覆盖）', color: 'var(--color-info)',
      icon: 'M4 4h16v6H4zM4 14h16v6H4z',
      keywords: '站点 类型 site type mteam cron 调度 扫描 回收 监控 hnr 做种 成人 adult api 基址 代理 全站 限免 免费 free 窗口 promotion 魔力 抢种' },
    { id: 'observation', title: '记录与观测 · 本地观测', subtitle: '用途=长期数据分析：逐小时把在管种快照写入独立数据库，供离线复盘调参（实验性、默认关）', color: 'var(--color-violet)',
      icon: 'M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12zM12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z',
      keywords: '实验 观测 observation 快照 数据 调参 离线 分析 experimental' },
    { id: 'logging', title: '记录与观测 · 程序日志', subtitle: '用途=程序运行诊断：级别、轮转保留、压缩与时区', color: 'var(--color-info)',
      icon: 'M4 6h16M4 12h16M4 18h10',
      keywords: '日志 log level 级别 轮转 keep 保留 压缩 compression xz gzip 时区 timezone' },
    { id: 'update', title: '更新', subtitle: '自动检测与立即检测新版本', color: 'var(--color-teal)',
      icon: 'M23 4v6h-6M1 20v-6h6M3.5 9a9 9 0 0 1 14.9-3.4L23 10M1 14l4.6 4.4A9 9 0 0 0 20.5 15',
      keywords: '更新 update 版本 version 检测 检查 升级 自动 auto check' },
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
                scopes={cfg.global.network.scopes}
                hasProxy={!!cfg.global.network.proxy_url}
                onscope={setChannelScope}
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
              <p class="text-[0.7rem] font-semibold text-[var(--color-ink-dim)]">以下为高频数据采样间隔（非任务调度）：</p>
              <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
                {#each REFRESH_FIELDS as f (f.k)}
                  <Field label={f.l} hint={f.hint}>
                    <input class="field" type="number" min={f.min} max={f.max} step="1"
                      value={refresh[f.k]}
                      oninput={(e) => patchRefresh({ [f.k]: Math.max(f.min, Math.min(f.max, Math.round(+(e.currentTarget as HTMLInputElement).value))) })} />
                  </Field>
                {/each}
              </div>
              <p class="text-xs text-[var(--color-ink-faint)]">主页下载器卡片「近一段时间下/上行均速」的三档平滑窗口。下限 = T1（后端强制），上限 3600s。</p>
              <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
                {#each SPEED_WIN_LABELS as lbl, i (i)}
                  <Field label={lbl} hint="">
                    <input class="field" type="number" min={refresh.t1_secs} max={3600} step="1"
                      value={(refresh.dashboard_speed_windows_secs ?? [10, 300, 3600])[i]}
                      oninput={(e) => patchSpeedWin(i, +(e.currentTarget as HTMLInputElement).value)} />
                  </Field>
                {/each}
              </div>
              <div class="hairline space-y-2 pt-4">
                <span class="lbl">账号资料刷新 profile_cron</span>
                <p class="text-[0.7rem] text-[var(--color-ink-faint)]">按计划刷新各账号的做种魔力 / 分享率等资料（任务调度，非上面的高频采样）。</p>
                <CronPreset value={refresh.profile_cron ?? PROFILE_CRON_DEFAULT} inheritable={false} onchange={(v) => patchRefresh({ profile_cron: v ?? PROFILE_CRON_DEFAULT })} />
              </div>
            </div>
          {:else if c.id === 'sitetypes'}
            <div class="p-5">
              <SiteTypesSection siteTypes={cfg.site_types} onpatch={patchSiteType} />
            </div>
          {:else if c.id === 'observation'}
            <div class="space-y-4 p-5">
              <div class="flex items-center justify-between gap-3 rounded-lg border border-[var(--color-line)] p-3.5">
                <div class="pr-3">
                  <div class="text-sm font-semibold">启用本地观测</div>
                  <div class="text-xs leading-relaxed text-[var(--color-ink-faint)]">
                    每小时给在管种子与账号拍一张「数值快照」（人数 / 体积 / free / 实际产出 / 魔力等，<b>不含种子名、用户名、IP、凭据</b>），
                    写入本机 <code class="num text-[var(--color-amber)]">data/observations.db</code> 并长期保留，供日后用数据（含 AI）复盘「什么样的种子真正涨得快」、回头微调选种偏好。<b>全程本地、绝不外发。</b>
                  </div>
                </div>
                <Toggle checked={observation.enabled} onchange={(v) => patchObservation({ enabled: v })} />
              </div>
              {#if observation.enabled}
                <div class="space-y-2">
                  <span class="lbl">采样计划 sample_cron</span>
                  <p class="text-[0.7rem] text-[var(--color-ink-faint)]">按计划给在管种拍一次快照（默认每小时）。</p>
                  <CronPreset value={observation.sample_cron ?? SAMPLE_CRON_DEFAULT} inheritable={false} onchange={(v) => patchObservation({ sample_cron: v ?? SAMPLE_CRON_DEFAULT })} />
                </div>
              {/if}
              <div class="rounded-lg border px-3.5 py-3 text-[0.78rem] leading-relaxed" style="border-color:rgba(231,185,74,0.45);background:rgba(231,185,74,0.06);color:var(--color-warn);">
                ⚠ 实验性功能、<b>默认关闭</b>、<b>不保证有效</b>。开启后无限保留快照、占用磁盘随时间增长；关闭后旧库不会自动删除。
                数据表结构、隐私说明与「如何用 AI 分析（含提示词模板）」详见
                <a class="underline hover:text-[var(--color-amber)]" href="https://github.com/well2333/autopt/blob/main/docs/observation.md" target="_blank" rel="noreferrer">本地观测说明文档 ↗</a>。
              </div>
            </div>
          {:else if c.id === 'logging'}
            <div class="grid gap-4 p-5 sm:grid-cols-2 lg:grid-cols-3">
              <Field label="日志级别 level" hint="error / warn / info / debug / trace；默认 info。">
                <select class="field" value={logging.level} onchange={(e) => patchLogging({ level: (e.currentTarget as HTMLSelectElement).value })}>
                  {#each LOG_LEVELS as lv (lv)}<option value={lv}>{lv}</option>{/each}
                </select>
              </Field>
              <Field label="保留文件数 keep_files" hint="保留多少个轮转后的历史日志文件。">
                <input class="field" type="number" min="0" step="1" value={logging.keep_files} oninput={(e) => patchLogging({ keep_files: Math.max(0, Math.round(+(e.currentTarget as HTMLInputElement).value)) })} />
              </Field>
              <Field label="压缩方式 compression" hint="轮转历史日志的压缩格式。">
                <select class="field" value={logging.compression} onchange={(e) => patchLogging({ compression: (e.currentTarget as HTMLSelectElement).value })}>
                  {#each LOG_COMPRESSIONS as cmp (cmp)}<option value={cmp}>{cmp}</option>{/each}
                </select>
              </Field>
              <Field label="xz 级别 xz_level" hint="0–9；仅 compression=xz 时有意义。越高压缩比越好但更慢。">
                <input class="field" type="number" min="0" max="9" step="1" value={logging.xz_level} disabled={logging.compression !== 'xz'} oninput={(e) => patchLogging({ xz_level: Math.max(0, Math.min(9, Math.round(+(e.currentTarget as HTMLInputElement).value))) })} />
              </Field>
              <Field label="时区 timezone" hint="日志时间戳时区：local（系统本地）或形如 +09:00 的偏移。">
                <input class="field" value={logging.timezone} oninput={(e) => patchLogging({ timezone: (e.currentTarget as HTMLInputElement).value })} placeholder="local 或 +09:00" />
              </Field>
            </div>
          {:else if c.id === 'update'}
            <div class="space-y-4 p-5">
              <div class="flex items-center justify-between gap-3 rounded-lg border border-[var(--color-line)] p-3.5">
                <div>
                  <div class="text-sm font-semibold">自动检测更新 auto_check</div>
                  <div class="text-xs text-[var(--color-ink-faint)]">启动及定期自动检查是否有新版本（仅检测，不会自动安装）。</div>
                </div>
                <Toggle checked={update.auto_check} onchange={(v) => patchUpdate({ auto_check: v })} />
              </div>
              {#if update.auto_check}
                <div class="space-y-2">
                  <span class="lbl">自动检查计划 check_cron</span>
                  <CronPreset value={update.check_cron ?? CHECK_CRON_DEFAULT} inheritable={false} onchange={(v) => patchUpdate({ check_cron: v ?? CHECK_CRON_DEFAULT })} />
                </div>
              {/if}
              <div class="flex items-center justify-between gap-3">
                <p class="text-xs text-[var(--color-ink-faint)]">立即向 GitHub 检测最新版本，结果以提示弹出。</p>
                <button class="btn btn-ghost btn-sm shrink-0" onclick={checkUpdateNow} disabled={checkingUpdate}>{checkingUpdate ? '检测中…' : '立即检测'}</button>
              </div>
            </div>
          {/if}
        </Collapsible>
      {/each}
    </div>
  {/if}
{/if}
