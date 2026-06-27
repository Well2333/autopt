<script lang="ts">
  import Modal from './Modal.svelte';
  import { configStore } from '../lib/config.svelte';

  // 未做选择且未开启时，在初次访问等时机征询一次。做过选择后不再弹。
  let dismissed = $state(false);
  // configStore.loading 初值为 true，故不能用它作门槛；cfg 为空就触发一次加载即可。
  $effect(() => {
    if (!configStore.cfg) configStore.load();
  });
  const cfg = $derived(configStore.cfg);
  const tel = $derived(cfg?.global.telemetry);
  const show = $derived(!dismissed && !!cfg && !(tel?.decided) && !(tel?.enabled));

  async function choose(participate: boolean) {
    if (!cfg) return;
    cfg.global.telemetry = {
      ...(cfg.global.telemetry ?? { enabled: false, region: 'auto' }),
      enabled: participate,
      decided: true,
    };
    dismissed = true;
    await configStore.saveNow();
  }
</script>

<Modal open={show} title="参与匿名优化计划？" onclose={() => choose(false)}>
  <div class="space-y-3 text-sm leading-relaxed text-[var(--color-ink-dim)]">
    <p>
      autopt 想通过<b>匿名、非隐私</b>的数据持续优化「选种/养号」策略。参与后，软件会把
      <b>种子的群体与产出特征</b>（体积、做种人数、下载人数、折扣、free 窗口、实测上行速率等）
      匿名上报，用于离线分析；你也能<b>拉取云端调教后的参数</b>让效果更好。
    </p>
    <p class="text-xs text-[var(--color-ink-faint)]">
      绝不上传站点用户名 / IP / 凭据 / 种子名；标识符做加盐哈希。数据产生时<b>即时上报</b>，失败自动顺延重试
      （抗网络抖动）；可随时在「全局 → 匿名遥测」关闭。不参与也完全不影响正常使用（继续用内置固定策略）。
    </p>
    <p class="text-xs text-[var(--color-ink-faint)]">
      说明：能否拉取云端参数取决于「最近 3 天内是否有过有效上报」——即参与并持续贡献数据者才享调优参数。
    </p>
  </div>
  {#snippet footer()}
    <button class="btn btn-ghost" onclick={() => choose(false)}>暂不参与</button>
    <button class="btn btn-primary" onclick={() => choose(true)}>参与计划</button>
  {/snippet}
</Modal>
