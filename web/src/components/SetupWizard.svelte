<script lang="ts">
  import { configStore } from '../lib/config.svelte';
  import { toasts } from '../lib/events.svelte';
  import type {
    AccountCfg, DownloaderCfg, DownloaderKind, ObservationConfig,
  } from '../lib/types';
  import Modal from './Modal.svelte';
  import Field from './Field.svelte';
  import Toggle from './Toggle.svelte';

  interface Props {
    open: boolean;
    onclose: () => void;
  }
  let { open, onclose }: Props = $props();

  const cfg = $derived(configStore.cfg);

  const STEPS = [
    { n: 1, title: '站点账号' },
    { n: 2, title: '下载器' },
    { n: 3, title: '养号偏好' },
    { n: 4, title: '特殊功能' },
    { n: 5, title: '完成' },
  ];
  let step = $state(1);

  // ---- step ① account ----
  let accId = $state('');
  let accKind = $state('');
  let apiKey = $state('');

  // ---- step ② downloader ----
  let dlId = $state('');
  let dlKind = $state<DownloaderKind>('qbittorrent');
  let dlUrl = $state('');
  let dlUser = $state('');
  let dlPass = $state('');

  // ---- step ③ preferences ----
  let strictness = $state(50);
  let uploadShare = $state(50);
  let maxAdd = $state(5);
  let capacityGib = $state<number | null>(null);

  // ---- step ④ special ----
  let observation = $state(false);
  let proxyUrl = $state('');

  let saving = $state(false);
  let initialized = $state(false);

  // Prefill from existing config the first time the wizard is opened.
  $effect(() => {
    if (open && cfg && !initialized) {
      initialized = true;
      step = 1;
      accKind = cfg.site_types[0]?.kind ?? 'mteam';
      dlKind = 'qbittorrent';
      observation = cfg.global.observation?.enabled ?? false;
      proxyUrl = cfg.global.network.proxy_url ?? '';
    }
    if (!open) initialized = false;
  });

  function strictnessLabel(s: number): string {
    if (s <= 20) return '宽松';
    if (s <= 40) return '较宽松';
    if (s <= 60) return '均衡';
    if (s <= 80) return '较严格';
    return '严格';
  }

  function next() { if (step < STEPS.length) step += 1; }
  function prev() { if (step > 1) step -= 1; }

  async function finish() {
    if (!cfg || saving) return;
    saving = true;
    try {
      // ① account (create or reuse) — only when an id was provided.
      const id = accId.trim();
      if (id) {
        let acc = cfg.accounts.find((a) => a.id === id);
        if (!acc) {
          const blank: AccountCfg = {
            id,
            kind: accKind || (cfg.site_types[0]?.kind ?? 'mteam'),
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
            paid_min_ratio: 2,
            paid_min_surplus_gb: 100,
            upload_share: uploadShare,
            recommend_strictness: strictness,
            auto_tune: true,
            max_add_per_cycle: maxAdd,
            enabled: true,
            include_adult: false,
            downloaders: [],
          };
          cfg.accounts = [...cfg.accounts, blank];
          acc = cfg.accounts[cfg.accounts.length - 1];
        } else {
          acc.kind = accKind || acc.kind;
        }
        // api key (plaintext only when freshly entered)
        if (apiKey.trim()) acc.api_key = apiKey.trim();
        // ③ preferences
        acc.recommend_strictness = strictness;
        acc.upload_share = uploadShare;
        acc.max_add_per_cycle = maxAdd;

        // ② downloader (append if id given and not duplicate)
        const did = dlId.trim();
        if (did && dlUrl.trim() && !acc.downloaders.some((x) => x.id === did)) {
          const newDl: DownloaderCfg = {
            id: did,
            kind: dlKind,
            url: dlUrl.trim(),
            username: dlUser.trim(),
            has_password: false,
            capacity_cap: capacityGib != null && !isNaN(capacityGib)
              ? Math.round(capacityGib * 1024 ** 3)
              : null,
            save_path: null,
            category: null,
            management_scope: { mode: 'by_tag' },
            weight: 1,
            extra_buffer_bytes: 0,
            reclaim_strategy: 'passive',
            preference: 'balanced',
            max_managed_torrents: null,
            upload_idle_secs: 21600,
            upload_max_idle_secs: 172800,
            upload_probe_secs: 900,
            bonus_min_gain_hourly: 0.02,
            paused_on_add: true,
            force_seed_top_n: 0,
            force_seed_upload_limit_bps: 0,
            prune_out_of_slot_regulars: true,
            enabled: true,
          };
          if (dlPass.trim()) newDl.password = dlPass.trim();
          acc.downloaders = [...acc.downloaders, newDl];
        }
      }

      // ④ special functions — global scope（保留既有 sample_cron，缺省用后端默认每小时）
      const obs: ObservationConfig = {
        enabled: observation,
        sample_cron: cfg.global.observation?.sample_cron ?? '0 0 * * * *',
      };
      cfg.global.observation = obs;
      const p = proxyUrl.trim();
      cfg.global.network.proxy_url = p ? p : null;

      const ok = await configStore.saveNow();
      if (ok) {
        toasts.ok('向导配置已保存');
        onclose();
        // reset transient secrets
        apiKey = '';
        dlPass = '';
      }
    } finally {
      saving = false;
    }
  }
</script>

<Modal {open} title="设置向导" size="lg" {onclose}>
  {#if cfg}
    <!-- step indicator -->
    <div class="mb-5 flex items-center gap-1.5">
      {#each STEPS as s (s.n)}
        <div class="flex flex-1 items-center gap-1.5">
          <span
            class="num flex h-6 w-6 shrink-0 items-center justify-center rounded-full text-[0.7rem] font-bold transition-colors"
            style="background:{step >= s.n ? 'var(--color-amber)' : 'var(--color-line)'};color:{step >= s.n ? '#1a1206' : 'var(--color-ink-faint)'};"
          >{s.n}</span>
          <span class="hidden text-[0.7rem] font-semibold sm:inline {step === s.n ? 'text-[var(--color-amber)]' : 'text-[var(--color-ink-faint)]'}">{s.title}</span>
          {#if s.n < STEPS.length}<span class="h-px flex-1" style="background:var(--color-line);"></span>{/if}
        </div>
      {/each}
    </div>

    {#if step === 1}
      <div class="space-y-4">
        <p class="text-xs leading-relaxed text-[var(--color-ink-faint)]">填入第一个养号账号与其站点 API Key。已存在同名账号时将复用并更新。</p>
        <Field label="账号 ID" hint="唯一标识，例如 mteam-main。留空可跳过本步。">
          <input class="field" bind:value={accId} placeholder="mteam-main" />
        </Field>
        <Field label="站点类型 kind" hint="决定继承的默认计划与 HnR。">
          <select class="field" bind:value={accKind}>
            {#each cfg.site_types as st (st.kind)}<option value={st.kind}>{st.kind}</option>{/each}
          </select>
        </Field>
        <Field label="API 密钥 api_key" hint="站点 API Key，加密保存；留空保持不变。">
          <input class="field" type="password" bind:value={apiKey} placeholder="粘贴 API Key" />
        </Field>
      </div>
    {:else if step === 2}
      <div class="space-y-4">
        <p class="text-xs leading-relaxed text-[var(--color-ink-faint)]">为上一步的账号添加一个下载器（qBittorrent）。留空可跳过。</p>
        <div class="rounded-lg border px-3.5 py-3 text-[0.78rem] leading-relaxed" style="border-color:rgba(240,86,106,0.45);background:rgba(240,86,106,0.08);color:var(--color-danger);">
          ⚠ 切勿让同一站点的多个账号使用同一公网 IP 的下载器，多账号同 IP 是封号高危行为。
        </div>
        <div class="grid grid-cols-2 gap-3">
          <Field label="标识 id" hint="同账号内不可重复。">
            <input class="field" bind:value={dlId} placeholder="qbit" />
          </Field>
          <Field label="类型 kind">
            <select class="field" bind:value={dlKind}>
              <option value="qbittorrent">qBittorrent</option>
            </select>
          </Field>
        </div>
        <Field label="地址 url" hint="Web 面板 / RPC 地址，如 https://host:port/。">
          <input class="field" bind:value={dlUrl} placeholder="https://host:port/" />
        </Field>
        <div class="grid grid-cols-2 gap-3">
          <Field label="用户名"><input class="field" bind:value={dlUser} placeholder="admin" /></Field>
          <Field label="密码" hint="加密保存。"><input class="field" type="password" bind:value={dlPass} /></Field>
        </div>
        <Field label="容量上限 (GiB)" hint="autopt 托管种子的目标占用上限；留空=不限。">
          <input class="field" type="number" min="0" step="0.1" bind:value={capacityGib} placeholder="无限制" />
        </Field>
      </div>
    {:else if step === 3}
      <div class="space-y-5">
        <p class="text-xs leading-relaxed text-[var(--color-ink-faint)]">设定养号偏好：筛选严格度、刷上行/刷魔力配额、每轮加种数。账号编辑页点「应用推荐」即依此自动生成规则。</p>
        <Field label="筛选严格度：宽松 ⟷ 严格">
          <div class="flex items-center gap-3">
            <span class="num text-xs font-semibold text-[var(--color-teal)] whitespace-nowrap">宽松</span>
            <input class="flex-1 accent-[var(--color-violet)]" type="range" min="0" max="100" step="5" bind:value={strictness} />
            <span class="num text-xs font-semibold text-[var(--color-violet)] whitespace-nowrap">严格</span>
            <span class="num w-24 text-right text-xs font-bold text-[var(--color-amber)]">{strictnessLabel(strictness)} {strictness}%</span>
          </div>
        </Field>
        <Field label="加种配额：刷上行 ⟷ 刷魔力">
          <div class="flex items-center gap-3">
            <span class="num text-xs font-semibold text-[var(--color-teal)] whitespace-nowrap">上行 {uploadShare}%</span>
            <input class="flex-1 accent-[var(--color-amber)]" type="range" min="0" max="100" step="5" bind:value={uploadShare} />
            <span class="num text-xs font-semibold text-[var(--color-violet)] whitespace-nowrap">魔力 {100 - uploadShare}%</span>
          </div>
        </Field>
        <Field label="每轮最多加种 max_add_per_cycle" hint="每次扫描最多自动添加多少个。">
          <input class="field" type="number" min="0" step="1" bind:value={maxAdd} />
        </Field>
      </div>
    {:else if step === 4}
      <div class="space-y-4">
        <div class="flex items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
          <div class="pr-3">
            <div class="text-sm font-semibold">实验功能 · 本地观测</div>
            <div class="text-xs leading-relaxed text-[var(--color-ink-faint)]">
              每小时给在管种子与账号拍一张「数值快照」（人数 / 体积 / free / 实际产出 / 魔力等，<b>不含种子名、用户名、IP、凭据</b>），
              写入本机 <code class="num text-[var(--color-amber)]">data/observations.db</code> 并长期保留，供你日后用数据（含 AI）复盘「什么样的种子真正涨得快」。<b>全程本地、绝不外发。</b>
            </div>
          </div>
          <Toggle checked={observation} onchange={(v) => (observation = v)} />
        </div>
        <p class="text-[0.7rem] leading-snug text-[var(--color-warn)]">
          ⚠ 实验性、默认关、<b>不保证有效</b>；开启后磁盘占用随时间增长。
          详情见 <a class="underline hover:text-[var(--color-amber)]" href="https://github.com/well2333/autopt/blob/main/docs/observation.md" target="_blank" rel="noreferrer">本地观测说明文档 ↗</a>。
        </p>
        <Field label="代理地址 proxy_url" hint="支持 http:// 与 socks5://；留空=不使用代理。各类请求是否走代理可在「全局 · 网络与代理」细化。">
          <input class="field" bind:value={proxyUrl} placeholder="http://127.0.0.1:7890 或 socks5://127.0.0.1:1080" />
        </Field>
      </div>
    {:else if step === 5}
      <div class="space-y-3 text-center">
        <div class="mx-auto flex h-12 w-12 items-center justify-center rounded-full" style="background:var(--color-amber-glow);">
          <svg viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="var(--color-amber)" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><path d="M20 6 9 17l-5-5"/></svg>
        </div>
        <p class="text-sm font-semibold text-[var(--color-ink)]">准备就绪</p>
        <p class="text-xs leading-relaxed text-[var(--color-ink-faint)]">
          点「完成」保存以上配置。之后可在「账号」页继续微调养号偏好，系统会据此自动选种。本向导随时可从侧栏「设置向导」重新打开。
        </p>
      </div>
    {/if}
  {:else}
    <p class="text-sm text-[var(--color-ink-faint)]">配置加载中…</p>
  {/if}

  {#snippet footer()}
    <button class="btn btn-ghost" onclick={prev} disabled={step === 1 || saving}>上一步</button>
    {#if step < STEPS.length}
      <button class="btn btn-ghost" onclick={next} disabled={saving}>跳过</button>
      <button class="btn btn-primary" onclick={next} disabled={saving}>下一步</button>
    {:else}
      <button class="btn btn-primary" onclick={finish} disabled={saving || !cfg}>{saving ? '保存中…' : '完成'}</button>
    {/if}
  {/snippet}
</Modal>
