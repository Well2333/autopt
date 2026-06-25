<script lang="ts">
  interface Props {
    label: string;
    value: string;
    unit?: string;
    sub?: string;
    accent?: 'amber' | 'teal' | 'info' | 'violet';
    icon: string;
    delay?: number;
  }
  let { label, value, unit, sub, accent = 'amber', icon, delay = 0 }: Props = $props();
  const color = $derived(
    accent === 'teal' ? 'var(--color-teal)' : accent === 'info' ? 'var(--color-info)' : accent === 'violet' ? 'var(--color-violet)' : 'var(--color-amber)'
  );
</script>

<div class="panel fade-up relative overflow-hidden p-5" style="animation-delay:{delay}ms;">
  <div class="absolute -right-6 -top-6 h-24 w-24 rounded-full opacity-[0.07] blur-xl" style="background:{color};"></div>
  <div class="flex items-start justify-between">
    <span class="lbl">{label}</span>
    <div class="grid h-8 w-8 place-items-center rounded-lg" style="background:color-mix(in srgb, {color} 12%, transparent);border:1px solid color-mix(in srgb, {color} 28%, transparent);">
      <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke={color} stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d={icon}/></svg>
    </div>
  </div>
  <div class="mt-4 flex items-baseline gap-1.5">
    <span class="num text-3xl font-bold tracking-tight" style="color:var(--color-ink);">{value}</span>
    {#if unit}<span class="num text-sm font-medium text-[var(--color-ink-faint)]">{unit}</span>{/if}
  </div>
  {#if sub}<p class="num mt-1.5 text-xs text-[var(--color-ink-faint)]">{sub}</p>{/if}
</div>
