<script lang="ts">
  interface Props { size?: number; }
  let { size = 30 }: Props = $props();
</script>

<div class="flex items-center gap-2.5 select-none">
  <div
    class="relative grid place-items-center rounded-lg"
    style="width:{size}px;height:{size}px;background:linear-gradient(145deg,var(--color-amber),var(--color-amber-soft));box-shadow:0 4px 14px -6px var(--color-amber);"
  >
    <!-- upward seed/arrow glyph -->
    <svg viewBox="0 0 24 24" width={size * 0.62} height={size * 0.62} fill="none" stroke="#1a1206" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round">
      <path d="M12 19V6" />
      <path d="M6 12l6-6 6 6" />
      <path d="M5 21h14" />
    </svg>
  </div>
  <div class="leading-none">
    <div class="text-[0.95rem] font-extrabold tracking-tight">autopt</div>
    <div class="num text-[0.6rem] uppercase tracking-[0.22em] text-[var(--color-ink-faint)]">control</div>
  </div>
</div>
