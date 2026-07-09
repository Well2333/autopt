<script lang="ts">
  import type { RulesSchema } from '../lib/types';
  import { toasts } from '../lib/events.svelte';

  interface Props { schema: RulesSchema | null; }
  let { schema }: Props = $props();

  let openFields = $state(false);
  let copied = $state(false);

  async function copyPrompt() {
    if (!schema) return;
    try {
      await navigator.clipboard.writeText(schema.ai_prompt_template);
      copied = true;
      toasts.ok('已复制 AI 提示词到剪贴板');
      setTimeout(() => (copied = false), 1800);
    } catch {
      toasts.err('复制失败，请手动选择文本');
    }
  }

  const typeTone: Record<string, string> = {
    string: 'b-info', int: 'b-amber', float: 'b-amber', bool: 'b-teal',
  };
  function toneFor(t: string) {
    if (t.startsWith('array')) return 'b-violet';
    return typeTone[t] || 'b-mute';
  }
</script>

<div class="panel sticky top-4 overflow-hidden">
  <div class="flex items-center gap-2 border-b border-[var(--color-line)] px-4 py-3">
    <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="var(--color-amber)" stroke-width="2" stroke-linecap="round"><path d="M8 3H7a2 2 0 0 0-2 2v5a2 2 0 0 1-2 2 2 2 0 0 1 2 2v5a2 2 0 0 0 2 2h1M16 3h1a2 2 0 0 1 2 2v5a2 2 0 0 0 2 2 2 2 0 0 0-2 2v5a2 2 0 0 1-2 2h-1"/></svg>
    <h3 class="text-sm font-bold">Rhai 规则参考</h3>
  </div>

  {#if !schema}
    <div class="space-y-2 p-4">{#each Array(4) as _, i (i)}<div class="skel h-6"></div>{/each}</div>
  {:else}
    <div class="space-y-4 p-4">
      <p class="whitespace-pre-line text-xs leading-relaxed text-[var(--color-ink-dim)]">{schema.usage}</p>

      <button
        class="btn w-full {copied ? 'btn-ghost' : 'btn-primary'}"
        onclick={copyPrompt}
      >
        {#if copied}
          <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round"><path d="M20 6 9 17l-5-5"/></svg>
          已复制
        {:else}
          <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"/></svg>
          复制 AI 提示词
        {/if}
      </button>

      <div>
        <button class="flex w-full items-center justify-between rounded-lg bg-[var(--color-panel-2)] px-3 py-2 text-xs font-semibold text-[var(--color-ink-dim)] transition-colors hover:text-[var(--color-ink)]" onclick={() => (openFields = !openFields)}>
          <span>字段参考 · {schema.fields.length} 项</span>
          <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2.5" style="transform:rotate({openFields ? 180 : 0}deg);transition:transform 0.2s;"><path d="m6 9 6 6 6-6"/></svg>
        </button>
        {#if openFields}
          <div class="mt-2 max-h-[22rem] overflow-y-auto rounded-lg border border-[var(--color-line)]">
            <table class="w-full text-left text-xs">
              <tbody>
                {#each schema.fields as f (f.name)}
                  <tr class="border-b border-[var(--color-line-soft)] align-top last:border-0">
                    <td class="px-2.5 py-2">
                      <code class="num font-semibold text-[var(--color-amber)]">{f.name}</code>
                      <div><span class="badge {toneFor(f.type)} mt-1 !py-0">{f.type}</span></div>
                    </td>
                    <td class="px-2.5 py-2 text-[var(--color-ink-dim)]">
                      {f.desc}
                      <div class="num mt-0.5 text-[0.65rem] text-[var(--color-ink-faint)]">例 {f.example}</div>
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </div>
    </div>
  {/if}
</div>
