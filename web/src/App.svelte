<script lang="ts">
  import { router } from './lib/router.svelte';
  import { events } from './lib/events.svelte';
  import { configStore } from './lib/config.svelte';
  import { auth } from './lib/auth.svelte';
  import Sidebar from './components/Sidebar.svelte';
  import MobileBar from './components/MobileBar.svelte';
  import LogPanel from './components/LogPanel.svelte';
  import Toasts from './components/Toasts.svelte';
  import Login from './components/Login.svelte';
  import SetupWizard from './components/SetupWizard.svelte';
  import Dashboard from './pages/Dashboard.svelte';
  import Torrents from './pages/Torrents.svelte';
  import Accounts from './pages/Accounts.svelte';
  import Global from './pages/Global.svelte';

  let logOpen = $state(false);
  let wizardOpen = $state(false);
  let firstRunChecked = $state(false);

  // 无令牌时直接要求登录，避免无谓的 401 请求风暴。
  $effect(() => {
    if (!auth.token) auth.require();
  });

  $effect(() => {
    if (auth.token) events.connect();
  });

  // Bootstrap the shared config on startup (the default dashboard page does not
  // touch configStore), then auto-open the setup wizard once for first-run users
  // who have no accounts yet.
  $effect(() => {
    if (!auth.token) return;
    configStore.ensureLoaded();
    if (firstRunChecked) return;
    if (configStore.cfg) {
      firstRunChecked = true;
      if (configStore.cfg.accounts.length === 0) wizardOpen = true;
    }
  });

  const PAGES = { dashboard: Dashboard, torrents: Torrents, accounts: Accounts, global: Global };
  const Current = $derived(PAGES[router.current]);
  const logCount = $derived(events.logs.length);
</script>

<div class="relative z-10 flex min-h-screen">
  <!-- desktop sidebar -->
  <div class="hidden md:block">
    <div class="sticky top-0 h-screen">
      <Sidebar ontogglelog={() => (logOpen = true)} {logCount} onsetup={() => (wizardOpen = true)} />
    </div>
  </div>

  <!-- main column -->
  <div class="flex min-w-0 flex-1 flex-col">
    <div class="md:hidden">
      <MobileBar ontogglelog={() => (logOpen = true)} {logCount} onsetup={() => (wizardOpen = true)} />
    </div>

    <main class="mx-auto w-full max-w-7xl flex-1 px-4 py-5 md:px-7 md:py-7">
      {#key router.current}
        <div class="fade-up">
          <Current />
        </div>
      {/key}
    </main>

    <footer class="num border-t border-[var(--color-line-soft)] px-7 py-3 text-center text-[0.65rem] text-[var(--color-ink-faint)]">
      autopt · PT 养种自动化控制台
      <button
        type="button"
        onclick={() => auth.logout()}
        class="ml-2 underline decoration-dotted hover:text-[var(--color-ink-soft)]"
      >换令牌</button>
    </footer>
  </div>
</div>

<LogPanel open={logOpen} onclose={() => (logOpen = false)} />
<SetupWizard open={wizardOpen} onclose={() => (wizardOpen = false)} />
<Toasts />
{#if auth.needed}
  <Login />
{/if}
