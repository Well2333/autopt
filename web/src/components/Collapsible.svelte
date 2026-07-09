<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    title: string;
    subtitle?: string;
    /** svg path data for the leading icon */
    icon?: string;
    iconColor?: string;
    /** controlled open state */
    open: boolean;
    ontoggle: () => void;
    /** optional small count/badge text shown next to title */
    badge?: string;
    children: Snippet;
  }
  let { title, subtitle = '', icon = '', iconColor = 'var(--color-amber)', open, ontoggle, badge = '', children }: Props = $props();
</script>

<section class="panel overflow-hidden">
  <button
    type="button"
    class="flex w-full items-center justify-between gap-3 px-5 py-4 text-left transition-colors hover:bg-[var(--color-panel-2)]/40"
    aria-expanded={open}
    onclick={ontoggle}
  >
    <div class="flex min-w-0 items-center gap-2.5">
      {#if icon}
        <svg viewBox="0 0 24 24" width="17" height="17" fill="none" stroke={iconColor} stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="shrink-0"><path d={icon} /></svg>
      {/if}
      <div class="min-w-0">
        <div class="flex items-center gap-2">
          <h3 class="text-sm font-bold">{title}</h3>
          {#if badge}<span class="num rounded-full bg-[var(--color-amber-glow)] px-1.5 text-[0.65rem] text-[var(--color-amber)]">{badge}</span>{/if}
        </div>
        {#if subtitle}<p class="truncate text-xs text-[var(--color-ink-faint)]">{subtitle}</p>{/if}
      </div>
    </div>
    <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-ink-faint)" stroke-width="2.4" stroke-linecap="round" class="shrink-0" style="transform:rotate({open ? 90 : 0}deg);transition:transform .18s;"><path d="M9 6l6 6-6 6" /></svg>
  </button>
  {#if open}
    <div class="border-t border-[var(--color-line)] fade-up">
      {@render children()}
    </div>
  {/if}
</section>
