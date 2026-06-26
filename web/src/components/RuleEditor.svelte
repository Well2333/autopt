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

  // 不同字段类型适用不同的判定符号。
  const OPS_BY_TYPE: Record<string, RuleOp[]> = {
    bool: ['eq', 'ne'],
    int: ['eq', 'ne', 'lt', 'le', 'gt', 'ge'],
    float: ['eq', 'ne', 'lt', 'le', 'gt', 'ge'],
    string: ['eq', 'ne', 'contains'],
    'array<string>': ['contains', 'eq', 'ne'],
  };

  function fieldType(name: string): string {
    return fields.find((f) => f.name === name)?.type ?? 'string';
  }
  function allowedOps(name: string): { id: RuleOp; label: string }[] {
    const ids = OPS_BY_TYPE[fieldType(name)] ?? OPS.map((o) => o.id);
    return OPS.filter((o) => ids.includes(o.id));
  }
  function isBool(name: string): boolean {
    return fieldType(name) === 'bool';
  }

  // 单位选择：时间（秒为底）、容量（字节为底）。存储值统一换算到底单位。
  const SECS_UNITS: [string, number][] = [['天', 86400], ['小时', 3600], ['分钟', 60], ['秒', 1]];
  const BYTE_UNITS: [string, number][] = [['GiB', 2 ** 30], ['MiB', 2 ** 20], ['KiB', 2 ** 10], ['字节', 1]];
  const DISCOUNT_LABEL: Record<string, string> = {
    normal: '普通', percent50: '50% 折扣', percent70: '70% 折扣', free: 'Free 免费', free2x: '2x Free',
  };

  function fieldOptions(name: string): string[] {
    return fields.find((f) => f.name === name)?.options ?? [];
  }
  function fieldUnit(name: string): string {
    return fields.find((f) => f.name === name)?.unit ?? '';
  }
  function optLabel(opt: string): string {
    if (opt === 'true') return '是';
    if (opt === 'false') return '否';
    return DISCOUNT_LABEL[opt] ?? opt;
  }
  // 把底单位数值拆成 [数值, 单位]（取能整除的最大单位，便于阅读）。
  function splitUnit(value: string, units: [string, number][]): [string, string] {
    const n = Number(value);
    if (value === '' || !Number.isFinite(n)) return [value, units[units.length - 1][0]];
    if (n !== 0) {
      for (const [label, fac] of units) if (n % fac === 0) return [String(n / fac), label];
    }
    return [value, units[units.length - 1][0]];
  }
  // 数值 + 单位 → 底单位字符串。
  function joinUnit(num: string, label: string, units: [string, number][]): string {
    const fac = units.find((u) => u[0] === label)?.[1] ?? 1;
    const n = Number(num);
    return num !== '' && Number.isFinite(n) ? String(n * fac) : num;
  }

  // 规则模式二选一：结构化预设 或 Rhai 表达式（不再叠在一起）。初值取自传入规则。
  // svelte-ignore state_referenced_locally
  let mode = $state<'preset' | 'rhai'>(rule.rhai ? 'rhai' : 'preset');

  function patch(p: Partial<Rule>) {
    onchange({ ...rule, ...p });
  }

  function setMode(m: 'preset' | 'rhai') {
    mode = m;
    // 切到结构化预设时清空 rhai，使后端按条件求值（rhai 非空时优先于条件）
    if (m === 'preset' && rule.rhai) patch({ rhai: null });
  }
  function patchCond(i: number, p: Partial<Condition>) {
    const conditions = rule.conditions.map((c, j) => (j === i ? { ...c, ...p } : c));
    patch({ conditions });
  }
  // 切换字段时：若当前判定符不适用于新字段类型，自动回退到该类型的第一个有效符号；
  // 切到布尔字段时把值规整为 true/false。
  function changeField(i: number, field: string) {
    const ops = allowedOps(field).map((o) => o.id);
    const cur = rule.conditions[i];
    const op = ops.includes(cur.op) ? cur.op : ops[0];
    let value = cur.value;
    if (isBool(field) && value !== 'true' && value !== 'false') value = 'true';
    patchCond(i, { field, op, value });
  }
  function addCond() {
    const field = fields[0]?.name ?? 'size_gb';
    patch({
      conditions: [
        ...rule.conditions,
        { field, op: allowedOps(field)[0]?.id ?? 'eq', value: isBool(field) ? 'true' : '' },
      ],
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
    <button class="btn btn-ghost btn-xs" onclick={() => ondryrun(rule)} title="用最近的真实种子预览这条规则会命中哪些（不会下载或删除）">试运行</button>
    <button class="btn btn-danger btn-xs" onclick={onremove} aria-label="删除规则">✕</button>
  </div>

  <div class="space-y-3 p-3">
    <!-- 模式二选一：结构化预设 / Rhai -->
    <div class="inline-flex rounded-lg border border-[var(--color-line)] bg-[var(--color-surface)] p-0.5 text-xs">
      <button
        class="rounded-md px-2.5 py-1 font-semibold transition-colors"
        style={mode === 'preset' ? 'background:var(--color-amber);color:#1a1206;' : 'color:var(--color-ink-dim);'}
        onclick={() => setMode('preset')}
      >结构化预设</button>
      <button
        class="rounded-md px-2.5 py-1 font-semibold transition-colors"
        style={mode === 'rhai' ? 'background:var(--color-amber);color:#1a1206;' : 'color:var(--color-ink-dim);'}
        onclick={() => setMode('rhai')}
      >Rhai 表达式</button>
    </div>

    {#if mode === 'preset'}
    <!-- conditions -->
    <div class="space-y-2">
      {#each rule.conditions as cond, i (i)}
        {@const opts = fieldOptions(cond.field)}
        {@const unit = fieldUnit(cond.field)}
        <div class="flex flex-wrap items-center gap-2">
          {#if i > 0}
            <button
              class="num shrink-0 rounded-md border px-2 py-1 text-[0.65rem] font-bold uppercase transition-colors"
              style="color:{rule.combine === 'and' ? 'var(--color-amber)' : 'var(--color-info)'};border-color:var(--color-line);"
              onclick={() => patch({ combine: rule.combine === 'and' ? 'or' : 'and' })}
              title="点击切换 与/或（and=全部满足，or=任一满足）"
            >{rule.combine === 'and' ? '且' : '或'}</button>
          {:else}
            <span class="num shrink-0 px-2 text-[0.65rem] font-bold uppercase text-[var(--color-ink-faint)]">当</span>
          {/if}
          <select class="field !w-auto min-w-[9rem] flex-1 !py-1.5" value={cond.field} onchange={(e) => changeField(i, (e.currentTarget as HTMLSelectElement).value)}>
            {#each fields as f (f.name)}<option value={f.name}>{f.desc}（{f.name}）</option>{/each}
          </select>
          <select class="field !w-auto !py-1.5" value={cond.op} onchange={(e) => patchCond(i, { op: (e.currentTarget as HTMLSelectElement).value as RuleOp })}>
            {#each allowedOps(cond.field) as o (o.id)}<option value={o.id}>{o.label}</option>{/each}
          </select>
          {#if opts.length}
            <!-- 有限取值：下拉选择，避免手输出错 -->
            <select class="field !w-auto min-w-[7rem] flex-1 !py-1.5" value={cond.value} onchange={(e) => patchCond(i, { value: (e.currentTarget as HTMLSelectElement).value })}>
              <option value="" disabled>选择…</option>
              {#each opts as opt (opt)}<option value={opt}>{optLabel(opt)}</option>{/each}
            </select>
          {:else if unit === 'secs' || unit === 'bytes'}
            {@const units = unit === 'secs' ? SECS_UNITS : BYTE_UNITS}
            {@const su = splitUnit(cond.value, units)}
            <input type="number" class="field !w-24 flex-1 !py-1.5" placeholder="数值" value={su[0]} oninput={(e) => patchCond(i, { value: joinUnit((e.currentTarget as HTMLInputElement).value, su[1], units) })} />
            <select class="field !w-auto !py-1.5" value={su[1]} onchange={(e) => patchCond(i, { value: joinUnit(su[0], (e.currentTarget as HTMLSelectElement).value, units) })}>
              {#each units as u (u[0])}<option value={u[0]}>{u[0]}</option>{/each}
            </select>
          {:else if unit === 'gib' || unit === 'count'}
            <div class="flex flex-1 items-center gap-1.5">
              <input type="number" class="field !w-24 flex-1 !py-1.5" placeholder="值" value={cond.value} oninput={(e) => patchCond(i, { value: (e.currentTarget as HTMLInputElement).value })} />
              <span class="shrink-0 text-xs text-[var(--color-ink-faint)]">{unit === 'gib' ? 'GiB' : '个'}</span>
            </div>
          {:else}
            <input class="field !w-32 flex-1 !py-1.5" placeholder="值" value={cond.value} oninput={(e) => patchCond(i, { value: (e.currentTarget as HTMLInputElement).value })} />
          {/if}
          <button class="btn btn-ghost btn-xs shrink-0" onclick={() => removeCond(i)} aria-label="删除条件">✕</button>
        </div>
      {/each}
      <button class="btn btn-ghost btn-xs" onclick={addCond}>+ 添加条件</button>
    </div>
    {:else}
    <!-- rhai -->
    <div>
      <textarea
        class="field text-xs"
        rows="4"
        placeholder={'例：is_free && size_gb < 30.0 && seeders < 5\n支持 gb()/hours()/days() 等单位助手（可传整数）'}
        value={rule.rhai ?? ''}
        oninput={(e) => {
          const v = (e.currentTarget as HTMLTextAreaElement).value;
          patch({ rhai: v.trim() === '' ? null : v });
        }}
      ></textarea>
      <p class="mt-1.5 text-[0.7rem] leading-snug text-[var(--color-ink-faint)]">
        返回 bool 的表达式；可用字段如 is_free、size_gb、seeders、leechers、free_remaining_secs。
      </p>
    </div>
    {/if}
  </div>
</div>
