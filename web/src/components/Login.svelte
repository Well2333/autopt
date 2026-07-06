<script lang="ts">
  import { auth } from '../lib/auth.svelte';
  import { validateToken } from '../lib/api';

  let token = $state('');
  let submitting = $state(false);
  let error = $state('');

  async function submit(e: Event) {
    e.preventDefault();
    if (!token.trim() || submitting) return;
    submitting = true;
    error = '';
    // 先校验再保存：避免存了错误令牌后整页 401 刷屏，且能就地区分「令牌错误」与「连不上后端」。
    const r = await validateToken(token.trim());
    if (r === 'ok') {
      auth.set(token); // 校验通过 → 保存并重载
      return; // 页面即将重载
    }
    submitting = false;
    error = r === 'bad' ? '令牌错误，请重新输入' : '无法连接到后端（不是令牌问题，请检查服务是否在运行）';
  }
</script>

<div class="fixed inset-0 z-[100] flex items-center justify-center bg-black/60 p-4 backdrop-blur-sm">
  <form
    onsubmit={submit}
    class="w-full max-w-sm rounded-2xl border border-[var(--color-line-soft)] bg-[var(--color-surface)] p-6 shadow-2xl"
  >
    <h2 class="text-lg font-semibold text-[var(--color-ink)]">需要访问令牌</h2>
    <p class="mt-2 text-sm text-[var(--color-ink-soft)]">
      autopt 已开启令牌鉴权。请输入访问令牌——它在首次启动时生成并打印在日志里，也存于
      <code class="rounded bg-[var(--color-line-soft)] px-1">data/config.yaml</code> 的
      <code class="rounded bg-[var(--color-line-soft)] px-1">global.api_token</code>。
    </p>
    <input
      type="password"
      bind:value={token}
      autocomplete="current-password"
      placeholder="粘贴访问令牌"
      class="mt-4 w-full rounded-lg border border-[var(--color-line-soft)] bg-[var(--color-bg)] px-3 py-2 text-sm text-[var(--color-ink)] outline-none focus:border-[var(--color-accent)]"
    />
    {#if error}
      <p class="mt-2 text-sm text-red-500">{error}</p>
    {/if}
    <button
      type="submit"
      disabled={!token.trim() || submitting}
      class="mt-4 w-full rounded-lg bg-[var(--color-accent)] px-4 py-2 text-sm font-medium text-white disabled:opacity-50"
    >
      {submitting ? '校验中…' : '进入'}
    </button>
  </form>
</div>
