// A small history router. Paths map to views; query strings carry filters so every view is a link.

import { type AnchorHTMLAttributes, type MouseEvent, forwardRef, useMemo, useSyncExternalStore } from 'react';

export type Route =
  | { name: 'login' }
  | { name: 'setup' }
  | { name: 'new-project' }
  | { name: 'home' }
  | { name: 'overview'; org: string; project: string }
  | { name: 'get-started'; org: string; project: string }
  | { name: 'issues'; org: string; project: string }
  | { name: 'issue'; org: string; project: string; id: string; tab: string }
  | { name: 'releases'; org: string; project: string }
  | { name: 'release'; org: string; project: string; version: string }
  | { name: 'feedback'; org: string; project: string }
  | { name: 'usage'; org: string; project: string }
  | { name: 'settings'; org: string; project: string; tab: string }
  | { name: 'notfound' };

export function parseRoute(path: string): Route {
  const p = path.replace(/\/+$/, '').split('/').filter(Boolean).map(safeDecode);
  if (p.length === 0) return { name: 'home' };
  if (p[0] === 'login' && p.length === 1) return { name: 'login' };
  if (p[0] === 'setup' && p.length === 1) return { name: 'setup' };
  if (p[0] === 'new' && p.length === 1) return { name: 'new-project' };
  if (p.length === 1) return { name: 'notfound' };
  const [org, project, section, sub] = p;
  if (p.length === 2) return { name: 'overview', org, project };
  switch (section) {
    case 'issues':
      if (p.length === 3) return { name: 'issues', org, project };
      if (p.length === 4 || p.length === 5) return { name: 'issue', org, project, id: sub, tab: p[4] ?? 'details' };
      break;
    case 'releases':
      if (p.length === 3) return { name: 'releases', org, project };
      // A version may contain slashes once decoded; keep the rest whole.
      return { name: 'release', org, project, version: p.slice(3).join('/') };
    case 'get-started':
      if (p.length === 3) return { name: 'get-started', org, project };
      break;
    case 'feedback':
      if (p.length === 3) return { name: 'feedback', org, project };
      break;
    case 'usage':
      if (p.length === 3) return { name: 'usage', org, project };
      break;
    case 'settings':
      if (p.length <= 4) return { name: 'settings', org, project, tab: sub ?? 'keys' };
      break;
  }
  return { name: 'notfound' };
}

function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

// ---- Location store ------------------------------------------------------------------------

const listeners = new Set<() => void>();
const notify = () => listeners.forEach((l) => l());
addEventListener('popstate', notify);

function subscribe(l: () => void) {
  listeners.add(l);
  return () => listeners.delete(l);
}
const snapshot = () => location.pathname + location.search;

export function navigate(to: string, opts: { replace?: boolean; scroll?: boolean } = {}) {
  if (to === snapshot()) return;
  if (opts.replace) history.replaceState(null, '', to);
  else history.pushState(null, '', to);
  notify();
  if (!opts.replace && opts.scroll !== false) document.getElementById('main')?.scrollTo({ top: 0 });
}

/** Updates query parameters of the current path; empty values are removed. */
export function setQuery(params: Record<string, string | null | undefined>, opts: { replace?: boolean } = { replace: true }) {
  const q = new URLSearchParams(location.search);
  for (const [k, v] of Object.entries(params)) {
    if (v === null || v === undefined || v === '') q.delete(k);
    else q.set(k, v);
  }
  const s = q.toString();
  navigate(location.pathname + (s ? `?${s}` : ''), { ...opts, scroll: false });
}

export function useLocation() {
  const loc = useSyncExternalStore(subscribe, snapshot);
  return useMemo(() => {
    const i = loc.indexOf('?');
    const path = i < 0 ? loc : loc.slice(0, i);
    const search = i < 0 ? '' : loc.slice(i);
    return { path, search, route: parseRoute(path), query: new URLSearchParams(search) };
  }, [loc]);
}

export function useQueryParam(key: string, fallback = ''): string {
  return useLocation().query.get(key) ?? fallback;
}

/** `<a>` that keeps navigation inside the app (modifier clicks still open new tabs). */
export const Link = forwardRef<HTMLAnchorElement, AnchorHTMLAttributes<HTMLAnchorElement> & { href: string; replace?: boolean }>(
  function Link({ href, replace, onClick, ...rest }, ref) {
    const handle = (e: MouseEvent<HTMLAnchorElement>) => {
      onClick?.(e);
      if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || rest.target || rest.download !== undefined) return;
      if (!href.startsWith('/')) return;
      e.preventDefault();
      navigate(href, { replace });
    };
    return <a ref={ref} href={href} onClick={handle} {...rest} />;
  },
);
