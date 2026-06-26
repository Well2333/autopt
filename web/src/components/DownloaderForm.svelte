<script lang="ts">
  import type { DownloaderCfg } from '../lib/types';
  import { api, ApiError } from '../lib/api';
  import { toasts } from '../lib/events.svelte';
  import Modal from './Modal.svelte';
  import Field from './Field.svelte';
  import Toggle from './Toggle.svelte';

  interface Props { open: boolean; dl: DownloaderCfg | null; onclose: () => void; onsaved: () => void; }
  let { open, dl, onclose, onsaved }: Props = $props();

  const isEdit = $derived(!!dl);
  let id = $state('');
  let kind = $state('qbittorrent');
  let name = $state('');
  let url = $state('');
  let username = $state('');
  let password = $state('');
  let enabled = $state(true);
  let saving = $state(false);

  let lastId = $state<string | null>(null);
  $effect(() => {
    if (open && (dl?.id ?? '__new') !== lastId) {
      lastId = dl?.id ?? '__new';
      id = dl?.id ?? '';
      kind = dl?.kind ?? 'qbittorrent';
      name = dl?.name ?? '';
      url = dl?.url ?? '';
      username = dl?.username ?? '';
      password = '';
      enabled = dl?.enabled ?? true;
    }
    if (!open) lastId = null;
  });

  async function save() {
    if (!id.trim() || !url.trim()) { toasts.err('请填写 ID 与 URL'); return; }
    saving = true;
    try {
      await api.saveDownloader({
        id: id.trim(),
        kind: kind.trim(),
        name: name.trim() || id.trim(),
        url: url.trim(),
        username: username.trim(),
        password: password.trim() || undefined,
        enabled,
      });
      toasts.ok(isEdit ? '下载器已更新' : '下载器已添加');
      onsaved();
      onclose();
    } catch (e) {
      toasts.err(e instanceof ApiError ? (e.body || e.message) : '保存失败');
    } finally {
      saving = false;
    }
  }
</script>

<Modal {open} title={isEdit ? '编辑下载器' : '添加下载器'} {onclose}>
  <div class="space-y-4">
    <div class="grid grid-cols-2 gap-3">
      <Field label="标识 (id)" hint="下载器的唯一名。"><input class="field" bind:value={id} disabled={isEdit} placeholder="qbit" /></Field>
      <Field label="类型 (kind)" hint="qBittorrent 或 Transmission。"><input class="field" bind:value={kind} placeholder="qbittorrent" /></Field>
    </div>
    <Field label="名称 (name)" hint="下载器的显示名。"><input class="field" bind:value={name} placeholder="主下载器" /></Field>
    <Field label="地址 (url)" hint="Web 面板/RPC 地址，如 https://host:port/。"><input class="field" bind:value={url} placeholder="https://host:port/" /></Field>
    <div class="grid grid-cols-2 gap-3">
      <Field label="用户名" hint="登录凭据。"><input class="field" bind:value={username} placeholder="admin" /></Field>
      <Field label="密码" hint={isEdit && dl?.has_password ? '密码加密保存；留空则保持不变。' : '登录凭据，密码加密保存。'}>
        <input class="field" type="password" bind:value={password} placeholder={isEdit && dl?.has_password ? '••••••••' : ''} />
      </Field>
    </div>
    <div class="flex items-center justify-between gap-3">
      <div><span class="lbl">启用</span><div class="text-[0.7rem] text-[var(--color-ink-faint)]">是否连接该下载器。</div></div>
      <Toggle checked={enabled} onchange={(v) => (enabled = v)} />
    </div>
  </div>
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={onclose} disabled={saving}>取消</button>
    <button class="btn btn-primary" onclick={save} disabled={saving}>{saving ? '保存中…' : '保存'}</button>
  {/snippet}
</Modal>
