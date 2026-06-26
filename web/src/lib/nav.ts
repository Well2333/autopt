import type { Route } from './router.svelte';

export interface NavItem {
  id: Route;
  label: string;
  icon: string; // svg path data
}

export const NAV: NavItem[] = [
  {
    id: 'dashboard',
    label: '仪表盘',
    icon: 'M3 13h8V3H3v10zm0 8h8v-6H3v6zm10 0h8V11h-8v10zm0-18v6h8V3h-8z',
  },
  {
    id: 'torrents',
    label: '在管种子',
    icon: 'M4 4h16v4H4V4zm0 6h16v4H4v-4zm0 6h16v4H4v-4z',
  },
  {
    id: 'accounts',
    label: '账号',
    icon: 'M12 12a5 5 0 1 0 0-10 5 5 0 0 0 0 10zm0 2c-5 0-9 2.5-9 6v2h18v-2c0-3.5-4-6-9-6z',
  },
  {
    id: 'site-types',
    label: '站点类型',
    icon: 'M12 2a10 10 0 1 0 0 20 10 10 0 0 0 0-20zM2 12h20M12 2a15 15 0 0 1 0 20M12 2a15 15 0 0 0 0 20',
  },
  {
    id: 'global',
    label: '全局',
    icon: 'M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zm9 4-2.1 1.2.4 2.4-2 1.6-2.3-.8-1.8 1.6L12 22l-1.2-2.2-2.4.4-1.6-2 .8-2.3L4.8 14 3 12.8 5.2 11l-.4-2.4 2-1.6 2.3.8L11 6.2 12.8 4 14 6.2l2.4-.4 1.6 2-.8 2.3L21 12z',
  },
];
