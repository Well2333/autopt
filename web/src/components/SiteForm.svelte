<script lang="ts">
  import type { SiteCfg } from '../lib/types';
  import { api, ApiError } from '../lib/api';
  import { toasts } from '../lib/events.svelte';
  import Modal from './Modal.svelte';
  import Field from './Field.svelte';
  import Toggle from './Toggle.svelte';

  interface Props { open: boolean; site: SiteCfg | null; onclose: () => void; onsaved: () => void; }
  let { open, site, onclose, onsaved }: Props = $props();

  const isEdit = $derived(!!site);
  let id = $state('');
  let kind = $state('mteam');
  let base = $state('');
  let apiKey = $state('');
  let enabled = $state(true);
  let saving = $state(false);

  // sync when a different site is opened
  let lastId = $state<string | null>(null);
  $effect(() => {
    if (open && (site?.id ?? '__new') !== lastId) {
      lastId = site?.id ?? '__new';
      id = site?.id ?? '';
      kind = site?.kind ?? 'mteam';
      base = site?.base ?? '';
      apiKey = '';
      enabled = site?.enabled ?? true;
    }
    if (!open) lastId = null;
  });

  async function save() {
    if (!id.trim()) { toasts.err('请填写站点 ID'); return; }
    saving = true;
    try {
      await api.saveSite({
        id: id.trim(),
        kind: kind.trim(),
        api_key: apiKey.trim() || undefined,
        base: base.trim() || null,
        enabled,
      });
      toasts.ok(isEdit ? '站点已更新' : '站点已添加');
      onsaved();
      onclose();
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '保存失败');
    } finally {
      saving = false;
    }
  }
</script>

<Modal {open} title={isEdit ? '编辑站点' : '添加站点'} {onclose}>
  <div class="space-y-4">
    <Field label="站点 ID" hint="唯一标识，例如 mteam">
      <input class="field" bind:value={id} disabled={isEdit} placeholder="mteam" />
    </Field>
    <Field label="类型 (kind)">
      <input class="field" bind:value={kind} placeholder="mteam" />
    </Field>
    <Field label="Base URL（可选）" hint="留空使用默认地址">
      <input class="field" bind:value={base} placeholder="https://api.m-team.cc" />
    </Field>
    <Field label="API Key" hint={isEdit && site?.has_key ? '已配置密钥，留空则保持不变' : '站点 API 密钥'}>
      <input class="field" type="password" bind:value={apiKey} placeholder={isEdit && site?.has_key ? '••••••••（保持不变）' : '粘贴 API Key'} />
    </Field>
    <div class="flex items-center justify-between">
      <span class="lbl">启用</span>
      <Toggle checked={enabled} onchange={(v) => (enabled = v)} />
    </div>
  </div>
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={onclose} disabled={saving}>取消</button>
    <button class="btn btn-primary" onclick={save} disabled={saving}>{saving ? '保存中…' : '保存'}</button>
  {/snippet}
</Modal>
