// A small history router: paths map to views; query strings carry filters so views are linkable.

export type Route =
  | { name: 'login' }
  | { name: 'home' }
  | { name: 'issues'; org: string; project: string }
  | { name: 'issue'; org: string; project: string; id: string }
  | { name: 'releases'; org: string; project: string }
  | { name: 'settings'; org: string; project: string; tab: string }
  | { name: 'notfound' };

function parse(path: string): Route {
  const p = path.replace(/\/+$/, '').split('/').filter(Boolean).map(decodeURIComponent);
  if (p.length === 0) return { name: 'home' };
  if (p[0] === 'login') return { name: 'login' };
  if (p.length >= 3 && p[2] === 'issues') {
    if (p.length === 3) return { name: 'issues', org: p[0], project: p[1] };
    if (p.length === 4) return { name: 'issue', org: p[0], project: p[1], id: p[3] };
  }
  if (p.length === 3 && p[2] === 'releases') return { name: 'releases', org: p[0], project: p[1] };
  if (p.length >= 3 && p[2] === 'settings') return { name: 'settings', org: p[0], project: p[1], tab: p[3] ?? 'keys' };
  return { name: 'notfound' };
}

class Router {
  path = $state(location.pathname);
  search = $state(location.search);
  route = $derived(parse(this.path));
  query = $derived(new URLSearchParams(this.search));

  constructor() {
    addEventListener('popstate', () => this.sync());
  }

  private sync() {
    this.path = location.pathname;
    this.search = location.search;
  }

  go(to: string, opts: { replace?: boolean } = {}) {
    if (to === location.pathname + location.search) return;
    if (opts.replace) history.replaceState(null, '', to);
    else history.pushState(null, '', to);
    this.sync();
    if (!opts.replace) scrollTo({ top: 0 });
  }

  /** Updates query parameters of the current path (empty values are removed). */
  setQuery(params: Record<string, string | null | undefined>, opts: { replace?: boolean } = { replace: true }) {
    const q = new URLSearchParams(location.search);
    for (const [k, v] of Object.entries(params)) {
      if (v === null || v === undefined || v === '') q.delete(k);
      else q.set(k, v);
    }
    const s = q.toString();
    this.go(location.pathname + (s ? `?${s}` : ''), opts);
  }
}

export const router = new Router();

/** `<a href>` handler that keeps navigation inside the app. */
export function link(node: HTMLAnchorElement) {
  const onClick = (e: MouseEvent) => {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const href = node.getAttribute('href');
    if (!href || !href.startsWith('/') || node.target) return;
    e.preventDefault();
    router.go(href);
  };
  node.addEventListener('click', onClick);
  return { destroy: () => node.removeEventListener('click', onClick) };
}
