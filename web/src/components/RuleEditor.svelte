<script lang="ts">
  import type { Rule, Condition, RuleOp, SchemaField } from '../lib/types';

  interface Props {
    rule: Rule;
    fields: SchemaField[];
    index: number;
    onchange: (r: Rule) => void;
    onremove: () => void;
    ondryrun: (r: Rule) => void;
  }
  let { rule, fields, index, onchange, onremove, ondryrun }: Props = $props();

  const OPS: { id: RuleOp; label: string }[] = [
    { id: 'eq', label: '= 等于' },
    { id: 'ne', label: '≠ 不等于' },
    { id: 'lt', label: '< 小于' },
    { id: 'le', label: '≤ 小于等于' },
    { id: 'gt', label: '> 大于' },
    { id: 'ge', label: '≥ 大于等于' },
    { id: 'contains', label: '包含' },
  ];

  function hasRhai() {
    return !!rule.rhai;
  }
  let showRhai = $state(hasRhai());

  function patch(p: Partial<Rule>) {
    onchange({ ...rule, ...p });
  }
  function patchCond(i: number, p: Partial<Condition>) {
    const conditions = rule.conditions.map((c, j) => (j === i ? { ...c, ...p } : c));
    patch({ conditions });
  }
  function addCond() {
    patch({
      conditions: [...rule.conditions, { field: fields[0]?.name ?? 'size_gb', op: 'lt', value: '' }],
    });
  }
  function removeCond(i: number) {
    patch({ conditions: rule.conditions.filter((_, j) => j !== i) });
  }
</script>

<div class="panel-flat overflow-hidden" style="border-left:3px solid {rule.enabled ? 'var(--color-amber)' : 'var(--color-line)'};">
  <!-- header -->
  <div class="flex flex-wrap items-center gap-2 border-b border-[var(--color-line-soft)] px-3 py-2.5">
    <span class="num grid h-6 w-6 shrink-0 place-items-center rounded-md bg-[var(--color-panel-2)] text-xs font-bold text-[var(--color-ink-faint)]">{index + 1}</span>
    <input
      class="field !w-auto flex-1 !py-1.5 !font-semibold"
      style="font-family:var(--font-display)"
      placeholder="规则名称"
      value={rule.name}
      oninput={(e) => patch({ name: (e.currentTarget as HTMLInputElement).value })}
    />
    <label class="flex shrink-0 cursor-pointer items-center gap-1.5 text-xs text-[var(--color-ink-dim)]">
      <input type="checkbox" class="accent-[var(--color-amber)]" checked={rule.enabled} onchange={(e) => patch({ enabled: (e.currentTarget as HTMLInputElement).checked })} />
      启用
    </label>
    <button class="btn btn-ghost btn-xs" onclick={() => ondryrun(rule)} title="对该规则单独干跑">干跑</button>
    <button class="btn btn-danger btn-xs" onclick={onremove} aria-label="删除规则">✕</button>
  </div>

  <div class="space-y-3 p-3">
    <!-- conditions -->
    <div class="space-y-2">
      {#each rule.conditions as cond, i (i)}
        <div class="flex flex-wrap items-center gap-2">
          {#if i > 0}
            <button
              class="num shrink-0 rounded-md border px-2 py-1 text-[0.65rem] font-bold uppercase transition-colors"
              style="color:{rule.combine === 'and' ? 'var(--color-amber)' : 'var(--color-info)'};border-color:var(--color-line);"
              onclick={() => patch({ combine: rule.combine === 'and' ? 'or' : 'and' })}
              title="点击切换 与/或"
            >{rule.combine}</button>
          {:else}
            <span class="num shrink-0 px-2 text-[0.65rem] font-bold uppercase text-[var(--color-ink-faint)]">当</span>
          {/if}
          <select class="field !w-auto min-w-[8rem] flex-1 !py-1.5" value={cond.field} onchange={(e) => patchCond(i, { field: (e.currentTarget as HTMLSelectElement).value })}>
            {#each fields as f (f.name)}<option value={f.name}>{f.name} · {f.desc}</option>{/each}
          </select>
          <select class="field !w-auto !py-1.5" value={cond.op} onchange={(e) => patchCond(i, { op: (e.currentTarget as HTMLSelectElement).value as RuleOp })}>
            {#each OPS as o (o.id)}<option value={o.id}>{o.label}</option>{/each}
          </select>
          <input class="field !w-32 flex-1 !py-1.5" placeholder="值" value={cond.value} oninput={(e) => patchCond(i, { value: (e.currentTarget as HTMLInputElement).value })} />
          <button class="btn btn-ghost btn-xs shrink-0" onclick={() => removeCond(i)} aria-label="删除条件">✕</button>
        </div>
      {/each}
      <button class="btn btn-ghost btn-xs" onclick={addCond}>+ 添加条件</button>
    </div>

    <!-- rhai -->
    <div class="hairline pt-3">
      <button class="flex items-center gap-1.5 text-xs font-semibold text-[var(--color-ink-dim)] transition-colors hover:text-[var(--color-ink)]" onclick={() => (showRhai = !showRhai)}>
        <svg viewBox="0 0 24 24" width="13" height="13" fill="none" stroke="currentColor" stroke-width="2.5" style="transform:rotate({showRhai ? 90 : 0}deg);transition:transform 0.2s;"><path d="m9 18 6-6-6-6"/></svg>
        Rhai 表达式 {rule.rhai ? '（已设置，优先于结构化条件）' : '（可选）'}
      </button>
      {#if showRhai}
        <textarea
          class="field mt-2 text-xs"
          rows="3"
          placeholder={'例：is_free && size_gb < 30.0 && seeders < 5'}
          value={rule.rhai ?? ''}
          oninput={(e) => {
            const v = (e.currentTarget as HTMLTextAreaElement).value;
            patch({ rhai: v.trim() === '' ? null : v });
          }}
        ></textarea>
      {/if}
    </div>
  </div>
</div>
