<script lang="ts">
  import { toasts } from '../lib/events.svelte';
</script>

<div class="pointer-events-none fixed bottom-4 right-4 z-[200] flex w-[min(92vw,22rem)] flex-col gap-2">
  {#each toasts.items as t (t.id)}
    <div
      class="scale-in panel-flat pointer-events-auto flex items-start gap-2.5 px-3.5 py-3 text-sm shadow-xl"
      style="border-left: 3px solid {t.kind === 'ok'
        ? 'var(--color-teal)'
        : t.kind === 'err'
          ? 'var(--color-danger)'
          : 'var(--color-info)'};"
    >
      <span class="num mt-0.5 text-xs" style="color: {t.kind === 'ok' ? 'var(--color-teal)' : t.kind === 'err' ? 'var(--color-danger)' : 'var(--color-info)'};">
        {t.kind === 'ok' ? '✓' : t.kind === 'err' ? '✕' : 'ℹ'}
      </span>
      <span class="flex-1 text-[var(--color-ink)]">{t.msg}</span>
      <button class="text-[var(--color-ink-faint)] hover:text-[var(--color-ink)]" onclick={() => toasts.dismiss(t.id)} aria-label="关闭">✕</button>
    </div>
  {/each}
</div>
