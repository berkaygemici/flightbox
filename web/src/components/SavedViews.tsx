// Saved issue searches (Sentry's issue views): shared with the organization, starred per member,
// starred ones shown as tabs on the issue list.

import * as Dialog from '@radix-ui/react-dialog';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Bookmark, RefreshCw, Star, Trash2, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { type FormEvent, useEffect, useRef, useState } from 'react';
import { api } from '../lib/api';
import { useProject } from '../lib/project';
import { useMe } from '../lib/session';
import { toast } from './Toasts';
import { Menu, MenuItem, MenuLabel, MenuSep } from './ui';

export interface SavedView {
  id: string;
  name: string;
  query: string;
  querySort: string;
  projects: string[];
  isAllProjects: boolean;
  environments: string[];
  createdBy: { id: string; name: string; email: string } | null;
  starred: boolean;
  stars: number;
}

/** The organization's views that apply to this project (none chosen, all, or this one). */
export function useSavedViews() {
  const { org, project } = useProject();
  const q = useQuery({ queryKey: ['views', org], queryFn: () => api.get<SavedView[]>(`/organizations/${org}/group-search-views/`) });
  const views = (q.data ?? []).filter((v) => v.isAllProjects || !v.projects.length || v.projects.includes(String(project.id)));
  return { views, starred: views.filter((v) => v.starred) };
}

export interface CurrentSearch {
  query: string;
  sort: string;
  environment: string;
}

export function ViewsMenu({ current, active, onOpen }: { current: CurrentSearch; active: SavedView | null; onOpen: (v: SavedView) => void }) {
  const { org, project } = useProject();
  const me = useMe();
  const qc = useQueryClient();
  const { views } = useSavedViews();
  const [saving, setSaving] = useState(false);
  const [name, setName] = useState('');
  const nameRef = useRef<HTMLInputElement>(null);
  // The closing menu blurs whatever the dialog focused on mount; focus the name once both settled.
  useEffect(() => {
    if (!saving) return;
    const t = setTimeout(() => nameRef.current?.focus(), 80);
    return () => clearTimeout(t);
  }, [saving]);
  const base = `/organizations/${org}/group-search-views/`;
  const refresh = () => void qc.invalidateQueries({ queryKey: ['views', org] });
  const mine = (v: SavedView) => v.createdBy?.id === me.user.id || me.user.isAdmin;
  const body = (n: string) => ({
    name: n,
    query: current.query,
    querySort: current.sort,
    projects: [Number(project.id)],
    environments: current.environment ? [current.environment] : [],
  });

  async function run(fn: () => Promise<unknown>, done: string) {
    try {
      await fn();
      toast(done);
      refresh();
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    }
  }
  async function save(e: FormEvent) {
    e.preventDefault();
    const n = name.trim();
    if (!n) return;
    try {
      const v = await api.post<SavedView>(base, { ...body(n), starred: true });
      toast(`Saved “${v.name}”`);
      setName('');
      setSaving(false);
      await qc.invalidateQueries({ queryKey: ['views', org] });
      onOpen(v);
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err), { tone: 'error' });
    }
  }

  return (
    <>
      <Menu
        width={290}
        noReturnFocus
        trigger={
          <button className="btn" aria-label="Saved views">
            <Bookmark size={14} /> Views
          </button>
        }
      >
        <MenuItem icon={<Bookmark size={14} />} onSelect={() => setTimeout(() => setSaving(true), 0)}>
          Save this search…
        </MenuItem>
        {active && mine(active) && (
          <MenuItem icon={<RefreshCw size={14} />} onSelect={() => void run(() => api.put(`${base}${active.id}/`, body(active.name)), `Updated “${active.name}”`)}>
            Update “{active.name}” with this search
          </MenuItem>
        )}
        {views.length > 0 && (
          <>
            <MenuSep />
            <MenuLabel>Saved views · starred ones are tabs</MenuLabel>
            {views.map((v) => (
              <div key={v.id} className="view-row">
                <button
                  className={`view-star ${v.starred ? 'on' : ''}`}
                  aria-label={v.starred ? `Unstar ${v.name}` : `Star ${v.name}`}
                  onClick={() => void run(() => api.post(`${base}${v.id}/starred/`, { starred: !v.starred }), v.starred ? `Removed “${v.name}” from tabs` : `“${v.name}” is now a tab`)}
                >
                  <Star size={13} />
                </button>
                <MenuItem onSelect={() => onOpen(v)} hint={v.query ? <span className="mono view-q">{v.query}</span> : undefined}>
                  {v.name}
                </MenuItem>
                {mine(v) && (
                  <button className="view-del" aria-label={`Delete ${v.name}`} onClick={() => void run(() => api.del(`${base}${v.id}/`), `Deleted “${v.name}”`)}>
                    <Trash2 size={13} />
                  </button>
                )}
              </div>
            ))}
          </>
        )}
      </Menu>
      <Dialog.Root open={saving} onOpenChange={setSaving}>
        <AnimatePresence>
          {saving && (
            <Dialog.Portal forceMount>
              <Dialog.Overlay asChild forceMount>
                <motion.div className="overlay" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: 0.15 }} />
              </Dialog.Overlay>
              <Dialog.Content asChild forceMount aria-describedby={undefined}>
                <motion.div className="dialog view-dialog" initial={{ opacity: 0, scale: 0.97, y: 8 }} animate={{ opacity: 1, scale: 1, y: 0 }} exit={{ opacity: 0, scale: 0.98, transition: { duration: 0.12 } }} transition={{ type: 'spring', stiffness: 500, damping: 36 }}>
                  <div className="dialog-head">
                    <Dialog.Title>Save this search</Dialog.Title>
                    <Dialog.Close className="btn ghost icon sm" aria-label="Close">
                      <X size={16} />
                    </Dialog.Close>
                  </div>
                  <form className="view-form" onSubmit={(e) => void save(e)}>
                    <label className="field">
                      <span className="field-l">Name</span>
                      <input ref={nameRef} className="input" autoFocus required maxLength={128} value={name} onChange={(e) => setName(e.target.value)} placeholder="Crashes on Windows" />
                    </label>
                    <p className="faint small view-save-q">
                      <span className="mono">{current.query || 'all issues'}</span>
                      {current.environment && <> · {current.environment}</>} · sorted by {current.sort}
                    </p>
                    <p className="faint small">Shared with the organization and added to your tabs.</p>
                    <button className="btn primary" disabled={!name.trim()}>
                      Save view
                    </button>
                  </form>
                </motion.div>
              </Dialog.Content>
            </Dialog.Portal>
          )}
        </AnimatePresence>
      </Dialog.Root>
    </>
  );
}
