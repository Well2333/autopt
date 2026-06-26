export type Route = 'dashboard' | 'torrents' | 'accounts' | 'site-types' | 'global';

const VALID: Route[] = ['dashboard', 'torrents', 'accounts', 'site-types', 'global'];

function parse(): Route {
  const h = location.hash.replace(/^#\/?/, '').split('?')[0] as Route;
  return VALID.includes(h) ? h : 'dashboard';
}

class Router {
  current = $state<Route>(parse());

  constructor() {
    window.addEventListener('hashchange', () => {
      this.current = parse();
    });
    if (!location.hash) location.hash = '#/dashboard';
  }

  go(r: Route) {
    location.hash = '#/' + r;
  }
}

export const router = new Router();
