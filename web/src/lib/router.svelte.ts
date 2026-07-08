export type Route = 'dashboard' | 'torrents' | 'accounts' | 'global';

const VALID: Route[] = ['dashboard', 'torrents', 'accounts', 'global'];

function parseRoute(): Route {
  const h = location.hash.replace(/^#\/?/, '').split('?')[0] as Route;
  return VALID.includes(h) ? h : 'dashboard';
}
function parseQuery(): Record<string, string> {
  const qs = location.hash.split('?')[1] || '';
  const out: Record<string, string> = {};
  new URLSearchParams(qs).forEach((v, k) => (out[k] = v));
  return out;
}

class Router {
  current = $state<Route>(parseRoute());
  /** 当前路由的查询参数（如 `#/accounts?acct=mteam&dl=qbit`），供跨页联动（点仪表盘直达设置卡）。 */
  query = $state<Record<string, string>>(parseQuery());

  constructor() {
    window.addEventListener('hashchange', () => {
      this.current = parseRoute();
      this.query = parseQuery();
    });
    if (!location.hash) location.hash = '#/dashboard';
  }

  go(r: Route, params?: Record<string, string>) {
    const qs = params && Object.keys(params).length ? '?' + new URLSearchParams(params).toString() : '';
    location.hash = '#/' + r + qs;
  }
}

export const router = new Router();
