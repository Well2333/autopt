<script lang="ts">
  import type { NetworkConfig, NetworkScopes } from '../lib/types';
  import Field from './Field.svelte';
  import Toggle from './Toggle.svelte';

  interface Props { net: NetworkConfig; onchange: (n: NetworkConfig) => void; }
  let { net, onchange }: Props = $props();

  // 基础设施类 scope（渠道类代理开关已移到「通知 · 各渠道卡片」就近设置）。
  const SCOPES: { key: keyof NetworkScopes; label: string }[] = [
    { key: 'site', label: 'PT 站点' },
    { key: 'downloader', label: '下载器' },
    { key: 'update', label: '更新检测/下载' },
  ];

  function setProxy(v: string) {
    const t = v.trim();
    onchange({ ...net, proxy_url: t ? t : null });
  }
  function setScope(key: keyof NetworkScopes, v: boolean) {
    onchange({ ...net, scopes: { ...net.scopes, [key]: v } });
  }
</script>

<section class="panel overflow-hidden">
  <div class="flex items-center gap-2 border-b border-[var(--color-line)] px-5 py-4">
    <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-violet)" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a15 15 0 0 1 0 18M12 3a15 15 0 0 0 0 18"/></svg>
    <h3 class="text-sm font-bold">网络 / 代理</h3>
  </div>

  <div class="space-y-5 p-5">
    <Field label="代理地址 proxy_url" hint="支持 http:// 与 socks5://（如 http://127.0.0.1:7890、socks5://127.0.0.1:1080）；留空=不使用代理。">
      <input class="field" value={net.proxy_url ?? ''} oninput={(e) => setProxy((e.currentTarget as HTMLInputElement).value)} placeholder="http://127.0.0.1:7890 或 socks5://127.0.0.1:1080" />
    </Field>

    <div class="hairline space-y-3 pt-5">
      <h4 class="num text-xs font-bold uppercase tracking-wider text-[var(--color-ink-dim)]">代理生效范围 (scopes)</h4>
      <p class="-mt-1 text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">勾选后该类请求才走代理。各通知渠道的代理开关已移到「通知」区各渠道卡片上就近设置。</p>
      <div class="grid gap-3 sm:grid-cols-2">
        {#each SCOPES as s (s.key)}
          <div class="flex items-center justify-between rounded-lg border border-[var(--color-line)] p-3.5">
            <div class="flex items-center gap-2">
              <span class="text-sm font-semibold">{s.label}</span>
            </div>
            <Toggle checked={net.scopes[s.key] === true} onchange={(v) => setScope(s.key, v)} />
          </div>
        {/each}
      </div>
    </div>
  </div>
</section>
