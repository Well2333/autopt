<script lang="ts">
  import { router } from './lib/router.svelte';
  import { events } from './lib/events.svelte';
  import { configStore } from './lib/config.svelte';
  import Sidebar from './components/Sidebar.svelte';
  import MobileBar from './components/MobileBar.svelte';
  import LogPanel from './components/LogPanel.svelte';
  import Toasts from './components/Toasts.svelte';
  import SetupWizard from './components/SetupWizard.svelte';
  import Dashboard from './pages/Dashboard.svelte';
  import Torrents from './pages/Torrents.svelte';
  import Accounts from './pages/Accounts.svelte';
  import Global from './pages/Global.svelte';

  let logOpen = $state(false);
  let wizardOpen = $state(false);
  let firstRunChecked = $state(false);

  $effect(() => {
    events.connect();
  });

  // First-run: auto-open the setup wizard once when there are no accounts yet.
  $effect(() => {
    if (firstRunChecked) return;
    if (configStore.cfg) {
      firstRunChecked = true;
      if (configStore.cfg.accounts.length === 0) wizardOpen = true;
      return;
    }
    if (!configStore.loading && !configStore.error) {
      configStore.load();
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
    </footer>
  </div>
</div>

<LogPanel open={logOpen} onclose={() => (logOpen = false)} />
<SetupWizard open={wizardOpen} onclose={() => (wizardOpen = false)} />
<Toasts />
