<script lang="ts">
  interface Props {
    checked: boolean;
    onchange: (v: boolean) => void;
    label?: string;
    danger?: boolean;
    disabled?: boolean;
  }
  let { checked, onchange, label, danger = false, disabled = false }: Props = $props();
  const on = $derived(checked);
</script>

<button
  type="button"
  role="switch"
  aria-checked={on}
  {disabled}
  class="inline-flex items-center gap-2.5 disabled:opacity-50"
  onclick={() => onchange(!checked)}
>
  <span
    class="relative h-5 w-9 shrink-0 rounded-full transition-colors duration-200"
    style="background:{on ? (danger ? 'var(--color-danger)' : 'var(--color-amber)') : 'var(--color-line)'};"
  >
    <span
      class="absolute top-0.5 h-4 w-4 rounded-full bg-white shadow transition-all duration-200"
      style="left:{on ? '1.125rem' : '0.125rem'};"
    ></span>
  </span>
  {#if label}<span class="text-sm text-[var(--color-ink-dim)]">{label}</span>{/if}
</button>
