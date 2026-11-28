import { useQuery } from '@tanstack/react-query';
import { BarChart3, Bug, Check, ChevronsUpDown, Gauge, LogOut, MessageSquareQuote, Plus, Rocket, Search, Settings, Keyboard } from 'lucide-react';
import { motion } from 'motion/react';
import { type ReactNode, useEffect, useState } from 'react';
import { api, type Overview } from '../lib/api';
import { compact } from '../lib/format';
import { isTyping, useHotkeys } from '../lib/hooks';
import { useProject, useLivePings } from '../lib/project';
import { Link, navigate, useLocation } from '../lib/router';
import { useMe, useSessionActions } from '../lib/session';
import { CommandPalette } from './CommandPalette';
import { Shortcuts } from './Shortcuts';
import { Logo } from './Logo';
import { Menu, MenuItem, MenuLabel, MenuSep } from './ui';
import { Toaster } from './Toasts';

const NAV = [
  { key: 'overview', path: '', label: 'Overview', icon: Gauge, hotkey: 'o' },
  { key: 'issues', path: '/issues', label: 'Issues', icon: Bug, hotkey: 'i' },
  { key: 'releases', path: '/releases', label: 'Releases', icon: Rocket, hotkey: 'r' },
  { key: 'feedback', path: '/feedback', label: 'Feedback', icon: MessageSquareQuote, hotkey: 'f' },
  { key: 'usage', path: '/usage', label: 'Usage', icon: BarChart3, hotkey: 'u' },
  { key: 'settings', path: '/settings', label: 'Settings', icon: Settings, hotkey: 's' },
] as const;

function section(name: string): string {
  if (name === 'issue') return 'issues';
  if (name === 'release') return 'releases';
  return name;
}

export function Shell({ children }: { children: ReactNode }) {
  const me = useMe();
  const { project, base, api: apiBase } = useProject();
  const { route } = useLocation();
  const { logout } = useSessionActions();
  const pings = useLivePings();
  const [palette, setPalette] = useState(false);
  const [help, setHelp] = useState(false);
  const current = section(route.name);

  const overview = useQuery({
    queryKey: ['overview', apiBase, '24h', ''],
    queryFn: () => api.get<Overview>(`${apiBase}/overview/?statsPeriod=24h`),
    refetchInterval: 30_000,
  });

  // `g` then a letter jumps between sections. It listens in the capture phase so the letter after
  // `g` never reaches a view's own single-key shortcuts (`r` would otherwise also resolve).
  useEffect(() => {
    let pending = 0;
    const onKey = (e: KeyboardEvent) => {
      if (e.metaKey || e.ctrlKey || e.altKey || isTyping(e)) return;
      if (document.querySelector('[role="dialog"], [role="menu"]')) return;
      if (pending && Date.now() - pending < 1000) {
        const n = NAV.find((x) => x.hotkey === e.key);
        pending = 0;
        if (n) {
          e.preventDefault();
          e.stopImmediatePropagation();
          navigate(base + n.path);
        }
        return;
      }
      if (e.key === 'g') {
        pending = Date.now();
        e.stopImmediatePropagation();
      }
    };
    addEventListener('keydown', onKey, true);
    return () => removeEventListener('keydown', onKey, true);
  }, [base]);
  useHotkeys({ '?': () => setHelp(true) });

  // Until the first event arrives, the setup guide sits at the top of the sidebar.
  const anyEvent = useQuery({
    queryKey: ['first-event', apiBase],
    queryFn: () => api.get<unknown[]>(`${apiBase}/events/?limit=1`),
    refetchInterval: (q) => (q.state.data?.length ? false : 10_000),
  });
  const waiting = anyEvent.data !== undefined && anyEvent.data.length === 0;
  const initials = (me.user.name || me.user.email).slice(0, 1).toUpperCase();
  const unresolved = overview.data?.unresolvedIssues ?? 0;

  return (
    <div className="shell">
      <aside className="side">
        <div className="side-top">
          <Link href={base} className="brand" aria-label="flightbox">
            <Logo size={22} ping={pings} />
          </Link>
        </div>

        <Menu
          align="start"
          width={240}
          trigger={
            <button className="proj">
              <span className="proj-glyph">{project.name.slice(0, 2).toUpperCase()}</span>
              <span className="proj-t">
                <span className="proj-name">{project.name}</span>
                <span className="proj-org">{project.organization.slug}</span>
              </span>
              <ChevronsUpDown size={14} className="proj-chev" />
            </button>
          }
        >
          <MenuLabel>Projects</MenuLabel>
          {me.projects.map((p) => (
            <MenuItem key={p.id} onSelect={() => navigate(`/${p.organization.slug}/${p.slug}`)} hint={p.id === project.id ? <Check size={14} /> : undefined}>
              {p.name}
            </MenuItem>
          ))}
          <MenuSep />
          <MenuItem icon={<Plus size={15} />} onSelect={() => navigate('/new')}>
            Add a game
          </MenuItem>
        </Menu>

        <button className="side-search" onClick={() => setPalette(true)}>
          <Search size={14} />
          <span>Search or jump to</span>
          <span className="kbd">⌘K</span>
        </button>

        <nav className="nav">
          {(waiting || current === 'get-started') && (
            <Link href={`${base}/get-started`} className={`nav-item nav-start ${current === 'get-started' ? 'on' : ''}`}>
              {current === 'get-started' && <motion.span layoutId="nav-ind" className="nav-ind" transition={{ type: 'spring', stiffness: 520, damping: 42 }} />}
              <Rocket size={16} strokeWidth={1.8} className="nav-ic" />
              <span className="nav-label">Get started</span>
              {waiting && <span className="nav-dot" />}
            </Link>
          )}
          {NAV.map((n) => {
            const on = current === n.key;
            const Icon = n.icon;
            return (
              <Link key={n.key} href={base + n.path} className={`nav-item ${on ? 'on' : ''}`} aria-current={on ? 'page' : undefined}>
                {on && <motion.span layoutId="nav-ind" className="nav-ind" transition={{ type: 'spring', stiffness: 520, damping: 42 }} />}
                <Icon size={16} strokeWidth={1.8} className="nav-ic" />
                <span className="nav-label">{n.label}</span>
                {n.key === 'issues' && unresolved > 0 && <span className="nav-count num">{compact(unresolved)}</span>}
              </Link>
            );
          })}
        </nav>

        <div className="side-foot">
          <button className="side-help" onClick={() => setHelp(true)}>
            <Keyboard size={14} /> Shortcuts <span className="kbd">?</span>
          </button>
          <Menu
            align="start"
            width={232}
            trigger={
              <button className="me">
                <span className="avatar">{initials}</span>
                <span className="me-t">
                  <span className="me-name">{me.user.name || me.user.email}</span>
                  <span className="me-role">{me.user.isAdmin ? 'Admin' : 'Member'}</span>
                </span>
              </button>
            }
          >
            <MenuLabel>{me.user.email}</MenuLabel>
            <MenuSep />
            <MenuItem icon={<Settings size={15} />} onSelect={() => navigate(`${base}/settings/tokens`)}>
              API tokens
            </MenuItem>
            <MenuItem
              icon={<LogOut size={15} />}
              onSelect={async () => {
                await logout();
                navigate('/login', { replace: true });
              }}
            >
              Sign out
            </MenuItem>
          </Menu>
        </div>
      </aside>

      <main id="main" className="main">
        {children}
      </main>

      <CommandPalette open={palette} onOpenChange={setPalette} />
      <Shortcuts open={help} onOpenChange={setHelp} />
      <Toaster />
    </div>
  );
}
