<script lang="ts">
  import type { Snippet } from 'svelte';

  interface Props {
    open: boolean;
    title: string;
    tone?: 'default' | 'danger' | 'warn';
    size?: 'md' | 'lg' | 'xl';
    onclose: () => void;
    children: Snippet;
    footer?: Snippet;
  }
  let { open, title, tone = 'default', size = 'md', onclose, children, footer }: Props = $props();

  const maxW = $derived(size === 'xl' ? 'max-w-3xl' : size === 'lg' ? 'max-w-2xl' : 'max-w-lg');

  function onkey(e: KeyboardEvent) {
    if (e.key === 'Escape') onclose();
  }

  // 把弹窗挂到 <body>，避免被有 transform 的页面容器（.fade-up）劫持 position:fixed 的定位。
  function portal(node: HTMLElement) {
    document.body.appendChild(node);
    return { destroy: () => node.remove() };
  }

  const accent = $derived(
    tone === 'danger' ? 'var(--color-danger)' : tone === 'warn' ? 'var(--color-warn)' : 'var(--color-amber)'
  );
</script>

<svelte:window onkeydown={open ? onkey : null} />

{#if open}
  <div
    use:portal
    class="fixed inset-0 z-[100] flex items-center justify-center p-4"
    role="dialog"
    aria-modal="true"
    aria-label={title}
  >
    <button
      class="absolute inset-0 bg-black/65 backdrop-blur-sm"
      aria-label="关闭"
      onclick={onclose}
    ></button>
    <div
      class="panel scale-in relative flex max-h-[90vh] w-full {maxW} flex-col overflow-hidden shadow-2xl"
      style="border-top: 3px solid {accent};"
    >
      <header class="flex items-center justify-between px-5 py-4">
        <h3 class="text-base font-bold tracking-tight">{title}</h3>
        <button class="btn btn-ghost btn-xs" onclick={onclose} aria-label="关闭">✕</button>
      </header>
      <div class="hairline flex-1 overflow-y-auto px-5 py-4 text-sm leading-relaxed text-[var(--color-ink-dim)]">
        {@render children()}
      </div>
      {#if footer}
        <footer class="hairline flex justify-end gap-2 bg-[var(--color-void)]/40 px-5 py-3.5">
          {@render footer()}
        </footer>
      {/if}
    </div>
  </div>
{/if}
