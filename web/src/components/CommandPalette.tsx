// ⌘K: jump to a page, an issue by short id, or search issue titles.

import * as Dialog from '@radix-ui/react-dialog';
import { useQuery } from '@tanstack/react-query';
import { ArrowRight, BarChart3, Bug, CornerDownLeft, Gauge, MessageSquareQuote, Rocket, Search, Settings } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { type ReactNode, useEffect, useMemo, useRef, useState } from 'react';
import { api, type Issue } from '../lib/api';
import { shortType, splitTitle } from '../lib/format';
import { useProject } from '../lib/project';
import { navigate } from '../lib/router';
import { useMe } from '../lib/session';
import { LevelMark } from './ui';

interface Item {
  id: string;
  group: string;
  label: ReactNode;
  sub?: ReactNode;
  icon: ReactNode;
  run: () => void;
}

function useDebounced<T>(v: T, ms: number): T {
  const [d, setD] = useState(v);
  useEffect(() => {
    const t = setTimeout(() => setD(v), ms);
    return () => clearTimeout(t);
  }, [v, ms]);
  return d;
}

export function CommandPalette({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const { base, api: apiBase, project } = useProject();
  const me = useMe();
  const [q, setQ] = useState('');
  const [sel, setSel] = useState(0);
  const listRef = useRef<HTMLDivElement>(null);
  const dq = useDebounced(q.trim(), 140);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        onOpenChange(!open);
      }
    };
    addEventListener('keydown', onKey);
    return () => removeEventListener('keydown', onKey);
  }, [open, onOpenChange]);

  useEffect(() => {
    if (open) {
      setQ('');
      setSel(0);
    }
  }, [open]);

  const search = useQuery({
    queryKey: ['palette', apiBase, dq],
    queryFn: () => api.get<Issue[]>(`${apiBase}/issues/?${new URLSearchParams({ query: dq, limit: '6', sort: 'date', statsPeriod: '' })}`),
    enabled: open && dq.length > 1,
    staleTime: 10_000,
  });

  const go = (to: string) => {
    onOpenChange(false);
    navigate(to);
  };

  const items = useMemo<Item[]>(() => {
    const out: Item[] = [];
    const ql = q.trim().toLowerCase();
    const short = /^([a-z0-9-]+-)?(\d+)$/i.exec(q.trim());
    if (short) {
      const id = short[1] ? q.trim().toUpperCase() : `${project.slug.toUpperCase()}-${short[2]}`;
      out.push({ id: 'jump', group: 'Jump to', label: <>Open issue <b className="mono">{id}</b></>, icon: <ArrowRight size={15} />, run: () => go(`${base}/issues/${id}`) });
    }
    for (const i of search.data ?? []) {
      const t = splitTitle(i.title, i.metadata?.type);
      out.push({
        id: `issue-${i.id}`,
        group: 'Issues',
        label: (
          <span className="pal-issue">
            <LevelMark level={i.level} crash={i.isCrash} />
            <b>{t.type ? shortType(t.type) : t.value}</b>
            {t.type && t.value && <span className="faint">{t.value}</span>}
          </span>
        ),
        sub: <span className="mono">{i.shortId}</span>,
        icon: <Bug size={15} />,
        run: () => go(`${base}/issues/${i.id}`),
      });
    }
    if (ql.length > 1)
      out.push({ id: 'search', group: 'Issues', label: <>Search issues for “{q.trim()}”</>, icon: <Search size={15} />, run: () => go(`${base}/issues?tab=all&query=${encodeURIComponent(q.trim())}`) });
    const pages = [
      { k: 'Overview', p: '', i: <Gauge size={15} /> },
      { k: 'Setup guide (connect the game)', p: '/get-started', i: <Rocket size={15} /> },
      { k: 'Issues', p: '/issues', i: <Bug size={15} /> },
      { k: 'Crashes', p: '/issues?tab=crashes', i: <Bug size={15} /> },
      { k: 'Releases', p: '/releases', i: <Rocket size={15} /> },
      { k: 'Player feedback', p: '/feedback', i: <MessageSquareQuote size={15} /> },
      { k: 'Usage', p: '/usage', i: <BarChart3 size={15} /> },
      { k: 'Client keys (DSN)', p: '/settings/keys', i: <Settings size={15} /> },
      { k: 'Alerts', p: '/settings/alerts', i: <Settings size={15} /> },
      { k: 'Debug files', p: '/settings/debug-files', i: <Settings size={15} /> },
      { k: 'Data & privacy', p: '/settings/project', i: <Settings size={15} /> },
      { k: 'AI assistants (MCP)', p: '/settings/mcp', i: <Settings size={15} /> },
      { k: 'Members', p: '/settings/members', i: <Settings size={15} /> },
      { k: 'API tokens', p: '/settings/tokens', i: <Settings size={15} /> },
    ];
    for (const pg of pages) if (!ql || pg.k.toLowerCase().includes(ql)) out.push({ id: `page-${pg.k}`, group: 'Go to', label: pg.k, icon: pg.i, run: () => go(base + pg.p) });
    if (!ql || 'add a game new project'.includes(ql)) out.push({ id: 'new-game', group: 'Go to', label: 'Add a game', icon: <ArrowRight size={15} />, run: () => go('/new') });
    for (const p of me.projects)
      if (p.id !== project.id && (!ql || p.name.toLowerCase().includes(ql)))
        out.push({ id: `proj-${p.id}`, group: 'Projects', label: p.name, sub: p.organization.slug, icon: <ArrowRight size={15} />, run: () => go(`/${p.organization.slug}/${p.slug}`) });
    return out;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [q, search.data, base, me.projects, project]);

  useEffect(() => setSel((s) => Math.min(s, Math.max(0, items.length - 1))), [items.length]);
  useEffect(() => {
    listRef.current?.querySelector(`[data-i="${sel}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [sel]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setSel((s) => Math.min(items.length - 1, s + 1));
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setSel((s) => Math.max(0, s - 1));
    } else if (e.key === 'Enter') {
      e.preventDefault();
      items[sel]?.run();
    }
  };

  let lastGroup = '';
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <AnimatePresence>
        {open && (
          <Dialog.Portal forceMount>
            <Dialog.Overlay asChild forceMount>
              <motion.div className="overlay" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: 0.15 }} />
            </Dialog.Overlay>
            <Dialog.Content asChild forceMount aria-describedby={undefined}>
              <motion.div
                className="palette"
                initial={{ opacity: 0, scale: 0.97, y: -8 }}
                animate={{ opacity: 1, scale: 1, y: 0 }}
                exit={{ opacity: 0, scale: 0.98, y: -4, transition: { duration: 0.12 } }}
                transition={{ type: 'spring', stiffness: 520, damping: 36 }}
              >
                <Dialog.Title className="sr-only">Search</Dialog.Title>
                <div className="pal-in">
                  <Search size={17} className="faint" />
                  <input
                    autoFocus
                    value={q}
                    onChange={(e) => {
                      setQ(e.target.value);
                      setSel(0);
                    }}
                    onKeyDown={onKeyDown}
                    placeholder="Search issues, type an issue id, or jump to a page"
                  />
                  {search.isFetching && <div className="spinner" style={{ width: 14, height: 14 }} />}
                </div>
                <div className="pal-list" ref={listRef}>
                  {items.length === 0 && <div className="pal-empty">Nothing matches “{q}”</div>}
                  {items.map((it, i) => {
                    const head = it.group !== lastGroup ? it.group : null;
                    lastGroup = it.group;
                    return (
                      <div key={it.id}>
                        {head && <div className="pal-group">{head}</div>}
                        <button data-i={i} className={`pal-item ${i === sel ? 'on' : ''}`} onMouseMove={() => setSel(i)} onClick={it.run}>
                          <span className="pal-ic">{it.icon}</span>
                          <span className="pal-label">{it.label}</span>
                          {it.sub && <span className="pal-sub">{it.sub}</span>}
                          {i === sel && <CornerDownLeft size={13} className="pal-enter" />}
                        </button>
                      </div>
                    );
                  })}
                </div>
                <div className="pal-foot">
                  <span><span className="kbd">↑</span><span className="kbd">↓</span> move</span>
                  <span><span className="kbd">↵</span> open</span>
                  <span><span className="kbd">esc</span> close</span>
                </div>
              </motion.div>
            </Dialog.Content>
          </Dialog.Portal>
        )}
      </AnimatePresence>
    </Dialog.Root>
  );
}
