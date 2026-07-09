<script lang="ts">
  import type { CronKind } from '../lib/cron';
  import { cronToPreset, presetToCron } from '../lib/cron';
  import { api } from '../lib/api';
  import { fmtRelFuture, fmtDateTime } from '../lib/format';

  interface Props {
    // current cron value; null = inherit site-type default
    value: string | null;
    // the inherited site-type default expression, shown as the inherit target
    inheritedExpr?: string | null;
    // whether the inherit toggle is shown (false for site-types which can't inherit)
    inheritable?: boolean;
    onchange: (next: string | null) => void;
  }
  let { value, inheritedExpr = null, inheritable = true, onchange }: Props = $props();

  const inheriting = $derived(value === null);

  // local preset state, seeded from the effective expr (re-synced via $effect below)
  // svelte-ignore state_referenced_locally
  let preset = $state(cronToPreset(value ?? inheritedExpr ?? '0 */15 * * * *'));
  // svelte-ignore state_referenced_locally
  let lastSyncedExpr = $state<string | null>(value);
  $effect(() => {
    // re-sync local preset if the external value changes (and isn't null)
    if (value !== lastSyncedExpr) {
      lastSyncedExpr = value;
      if (value !== null) preset = cronToPreset(value);
    }
  });

  const KINDS: { v: CronKind; l: string }[] = [
    { v: 'every_n_min', l: '每 N 分钟' },
    { v: 'every_n_hour', l: '每 N 小时' },
    { v: 'daily', l: '每天 HH:MM' },
    { v: 'hourly_at', l: '每小时第 M 分' },
    { v: 'custom', l: '自定义 cron' },
  ];

  function emit() {
    onchange(presetToCron($state.snapshot(preset)));
  }
  function setKind(k: CronKind) {
    preset = { ...preset, kind: k };
    emit();
  }
  function setN(n: number) {
    preset = { ...preset, n };
    emit();
  }
  function setHour(h: number) {
    preset = { ...preset, hour: h };
    emit();
  }
  function setMinute(m: number) {
    preset = { ...preset, minute: m };
    emit();
  }
  function setRaw(r: string) {
    preset = { ...preset, raw: r };
    emit();
  }

  function toggleInherit(on: boolean) {
    if (on) {
      onchange(null);
    } else {
      // adopt the inherited (or a sensible) expr as the starting point
      const start = inheritedExpr ?? '0 */15 * * * *';
      preset = cronToPreset(start);
      lastSyncedExpr = start;
      onchange(start);
    }
  }

  // effective expr (what will run) for preview
  const effective = $derived(inheriting ? inheritedExpr : presetToCron($state.snapshot(preset)));

  // next-run preview
  let nextRuns = $state<number[] | null>(null);
  let previewErr = $state(false);
  let nowMs = $state(Date.now());
  $effect(() => {
    const t = setInterval(() => (nowMs = Date.now()), 1000);
    return () => clearInterval(t);
  });
  $effect(() => {
    const expr = effective;
    if (!expr) {
      nextRuns = null;
      previewErr = false;
      return;
    }
    let cancelled = false;
    api
      .cronPreview(expr)
      .then((r) => {
        if (cancelled) return;
        previewErr = !r.valid;
        nextRuns = r.valid ? r.next : null;
      })
      .catch(() => {
        if (cancelled) return;
        previewErr = true;
        nextRuns = null;
      });
    return () => {
      cancelled = true;
    };
  });
  const nowSecs = $derived(Math.floor(nowMs / 1000));
</script>

<div class="space-y-2.5">
  {#if inheritable}
    <label class="flex cursor-pointer items-center gap-2 text-xs text-[var(--color-ink-dim)]">
      <input type="checkbox" class="accent-[var(--color-amber)]" checked={inheriting} onchange={(e) => toggleInherit((e.currentTarget as HTMLInputElement).checked)} />
      继承站点类型默认{#if inheritedExpr}<span class="num text-[var(--color-ink-faint)]">（{inheritedExpr}）</span>{/if}
    </label>
  {/if}

  {#if !inheriting}
    <div class="flex flex-wrap items-center gap-2">
      <select class="field !w-auto !py-1.5" value={preset.kind} onchange={(e) => setKind((e.currentTarget as HTMLSelectElement).value as CronKind)}>
        {#each KINDS as k (k.v)}<option value={k.v}>{k.l}</option>{/each}
      </select>

      {#if preset.kind === 'every_n_min'}
        <input type="number" min="1" max="59" class="field num !w-20 !py-1.5" value={preset.n} oninput={(e) => setN(+(e.currentTarget as HTMLInputElement).value)} />
        <span class="text-xs text-[var(--color-ink-faint)]">分钟</span>
      {:else if preset.kind === 'every_n_hour'}
        <input type="number" min="1" max="23" class="field num !w-20 !py-1.5" value={preset.n} oninput={(e) => setN(+(e.currentTarget as HTMLInputElement).value)} />
        <span class="text-xs text-[var(--color-ink-faint)]">小时</span>
      {:else if preset.kind === 'daily'}
        <input type="number" min="0" max="23" class="field num !w-16 !py-1.5" value={preset.hour} oninput={(e) => setHour(+(e.currentTarget as HTMLInputElement).value)} />
        <span class="text-xs text-[var(--color-ink-faint)]">时</span>
        <input type="number" min="0" max="59" class="field num !w-16 !py-1.5" value={preset.minute} oninput={(e) => setMinute(+(e.currentTarget as HTMLInputElement).value)} />
        <span class="text-xs text-[var(--color-ink-faint)]">分</span>
      {:else if preset.kind === 'hourly_at'}
        <span class="text-xs text-[var(--color-ink-faint)]">第</span>
        <input type="number" min="0" max="59" class="field num !w-16 !py-1.5" value={preset.minute} oninput={(e) => setMinute(+(e.currentTarget as HTMLInputElement).value)} />
        <span class="text-xs text-[var(--color-ink-faint)]">分</span>
      {:else}
        <input class="field num !w-auto flex-1 !py-1.5" placeholder="0 */15 * * * *" value={preset.raw} oninput={(e) => setRaw((e.currentTarget as HTMLInputElement).value)} />
      {/if}
    </div>
  {/if}

  <!-- preview -->
  <div class="num flex flex-wrap items-center gap-x-3 gap-y-1 text-[0.7rem]">
    {#if effective}
      <span class="text-[var(--color-ink-faint)]">表达式 <span class="text-[var(--color-amber)]">{effective}</span></span>
    {/if}
    {#if previewErr}
      <span class="text-[var(--color-danger)]">⚠ 无效 cron 表达式</span>
    {:else if nextRuns && nextRuns.length}
      <span class="text-[var(--color-ink-faint)]">下一次运行 <span class="text-[var(--color-teal)]">{fmtRelFuture(nextRuns[0] - nowSecs)}</span> · {fmtDateTime(nextRuns[0])}</span>
    {/if}
  </div>
</div>
