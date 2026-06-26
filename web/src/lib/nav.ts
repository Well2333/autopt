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
    id: 'rules',
    label: '规则',
    icon: 'M9 3v2H5v14h14v-4h2v6H3V3h6zm12.7 1.3a1 1 0 0 1 0 1.4l-9 9-3.5.6.6-3.5 9-9a1 1 0 0 1 1.4 0l1.5 1.5z',
  },
  {
    id: 'config',
    label: '配置',
    icon: 'M12 8a4 4 0 1 0 0 8 4 4 0 0 0 0-8zm9 4-2.1 1.2.4 2.4-2 1.6-2.3-.8-1.8 1.6L12 22l-1.2-2.2-2.4.4-1.6-2 .8-2.3L4.8 14 3 12.8 5.2 11l-.4-2.4 2-1.6 2.3.8L11 6.2 12.8 4 14 6.2l2.4-.4 1.6 2-.8 2.3L21 12z',
  },
  {
    id: 'notifications',
    label: '通知',
    icon: 'M12 2a6 6 0 0 0-6 6c0 4-1.5 5.5-2.5 6.5C3 15 3 16 4 16h16c1 0 1-1 .5-1.5C19.5 13.5 18 12 18 8a6 6 0 0 0-6-6zm-2.5 16a2.5 2.5 0 0 0 5 0h-5z',
  },
];
