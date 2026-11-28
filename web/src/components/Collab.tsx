// Who owns an issue, how urgent it is, and what the team said about it.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import * as Popover from '@radix-ui/react-popover';
import { Check as CheckIcon, ExternalLink, Link2, Pencil, Trash2, UserRound, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { type FormEvent, type ReactElement, useState } from 'react';
import { api, type Activity, type Member } from '../lib/api';
import { ago } from '../lib/format';
import { useProject } from '../lib/project';
import { useMe } from '../lib/session';
import { toast } from './Toasts';
import { Menu, MenuItem, MenuLabel, MenuSep, Tip } from './ui';

export interface Actor {
  type: string;
  id: string;
  name: string;
  email: string;
}

export const PRIORITIES = [
  { key: 'high', label: 'High' },
  { key: 'medium', label: 'Medium' },
  { key: 'low', label: 'Low' },
] as const;

export function initials(name: string | null | undefined): string {
  const parts = (name ?? '?').trim().split(/\s+|@/).filter(Boolean);
  return ((parts[0]?.[0] ?? '?') + (parts.length > 1 && !name?.includes('@') ? parts[1][0] : '')).toUpperCase();
}

export function AssigneeAvatar({ actor, size = 22 }: { actor: Actor | null | undefined; size?: number }) {
  if (!actor) return null;
  return (
    <Tip label={`Assigned to ${actor.name}`}>
      <span className="assignee" style={{ width: size, height: size, fontSize: size * 0.42 }}>
        {initials(actor.name)}
      </span>
    </Tip>
  );
}

export function PriorityMark({ priority }: { priority: string | undefined }) {
  if (!priority) return null;
  return (
    <span className={`prio prio-${priority}`} aria-label={`${priority} priority`}>
      <span />
      <span />
      <span />
    </span>
  );
}

export function useMembers() {
  const { org } = useProject();
  return useQuery({ queryKey: ['members', org], queryFn: () => api.get<Member[]>(`/organizations/${org}/members/`), staleTime: 60_000 });
}

/** A menu that assigns; `onAssign` gets the API value (`user:<id>` or empty to unassign). */
export function AssignMenu({ current, onAssign, trigger }: { current: Actor | null | undefined; onAssign: (v: string, label: string) => void; trigger: ReactElement }) {
  const me = useMe();
  const members = useMembers().data ?? [];
  return (
    <Menu trigger={trigger} width={240}>
      <MenuLabel>Assign to</MenuLabel>
      <MenuItem icon={<UserRound size={15} />} onSelect={() => onAssign(`user:${me.user.id}`, 'you')} hint={current?.id === me.user.id ? <CheckIcon size={14} /> : undefined}>
        Me
      </MenuItem>
      {members
        .filter((m) => m.id !== me.user.id)
        .map((m) => (
          <MenuItem
            key={m.id}
            icon={<span className="assignee sm">{initials(m.name || m.email)}</span>}
            onSelect={() => onAssign(`user:${m.id}`, m.name || m.email)}
            hint={current?.id === m.id ? <CheckIcon size={14} /> : undefined}
          >
            {m.name || m.email}
          </MenuItem>
        ))}
      {current && (
        <>
          <MenuSep />
          <MenuItem onSelect={() => onAssign('', 'nobody')}>Unassign</MenuItem>
        </>
      )}
    </Menu>
  );
}

export function PriorityMenu({ current, onChange, trigger }: { current: string | undefined; onChange: (p: string) => void; trigger: ReactElement }) {
  return (
    <Menu trigger={trigger} width={190}>
      <MenuLabel>Priority</MenuLabel>
      {PRIORITIES.map((p) => (
        <MenuItem key={p.key} icon={<PriorityMark priority={p.key} />} onSelect={() => onChange(p.key)} hint={current === p.key ? <CheckIcon size={14} /> : undefined}>
          {p.label}
        </MenuItem>
      ))}
    </Menu>
  );
}

// ---- Comments ------------------------------------------------------------------------------------

interface Note {
  id: string;
  type: 'note';
  data: { text: string };
  user: { id: string; name: string | null; email: string | null } | null;
  dateCreated: string;
}

const activityText = (a: Activity): string => {
  const d = a.data as Record<string, unknown>;
  switch (a.type) {
    case 'first_seen':
      return 'First seen';
    case 'set_resolved':
      return 'Resolved';
    case 'set_resolved_in_release':
      return d.resolution === 'in_next_release' ? 'Resolved in the next release' : `Resolved in ${String(d.version ?? '').split('@').pop()}`;
    case 'set_unresolved':
      return d.reason ? `Reopened (${String(d.reason).replace(/_/g, ' ')})` : 'Reopened';
    case 'set_ignored':
      return 'Ignored';
    case 'set_regression':
      return 'Came back (regression)';
    case 'set_escalating':
      return 'Escalating';
    case 'merge':
      return 'Merged other issues into this one';
    case 'unmerge_source':
      return `Split ${(d.fingerprints as string[] | undefined)?.length ?? 1} fingerprint(s) off into a new issue`;
    case 'unmerge_destination':
      return 'Split off from another issue';
    case 'assigned':
      return `Assigned to ${String(d.assigneeName ?? d.assigneeEmail ?? 'someone')}`;
    case 'unassigned':
      return 'Unassigned';
    case 'set_priority':
      return `Priority set to ${String(d.priority)}`;
    case 'create_issue':
      return `Linked ${String(d.title ?? d.location ?? 'a ticket')}`;
    default:
      return a.type.replace(/^set_/, '').replace(/_/g, ' ');
  }
};

export function ActivityTab({ issueId, activity }: { issueId: string; activity: Activity[] }) {
  const { org } = useProject();
  const me = useMe();
  const qc = useQueryClient();
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState('');
  const base = `/organizations/${org}/issues/${issueId}/comments/`;
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ['issue', org] });
  };

  async function post(e: FormEvent) {
    e.preventDefault();
    if (!text.trim()) return;
    setBusy(true);
    try {
      await api.post(base, { text });
      setText('');
      refresh();
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err), { tone: 'error' });
    } finally {
      setBusy(false);
    }
  }
  async function save(id: string) {
    try {
      await api.put(`${base}${id}/`, { text: draft });
      setEditing(null);
      refresh();
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err), { tone: 'error' });
    }
  }
  async function remove(id: string) {
    if (!window.confirm('Delete this comment?')) return;
    try {
      await api.del(`${base}${id}/`);
      refresh();
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err), { tone: 'error' });
    }
  }

  return (
    <div className="act-tab">
      <form className="composer card" onSubmit={post}>
        <span className="assignee">{initials(me.user.name || me.user.email)}</span>
        <textarea
          className="composer-in"
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) void post(e as unknown as FormEvent);
          }}
          placeholder="Add a comment: a repro, a lead, who is on it…"
          rows={3}
        />
        <div className="composer-bar">
          <span className="faint small">⌘↵ to post</span>
          <button className="btn primary sm" disabled={busy || !text.trim()}>
            Comment
          </button>
        </div>
      </form>
      <ol className="feed">
        <AnimatePresence initial={false}>
          {activity.map((a) => {
            const note = a.type === 'note' ? (a as unknown as Note) : null;
            const mine = note?.user?.id === me.user.id;
            return (
              <motion.li key={a.id} layout initial={{ opacity: 0, y: -6 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, height: 0 }} className={`feed-item ${note ? 'note' : ''}`}>
                <span className="feed-dot">{note ? initials(note.user?.name || note.user?.email) : null}</span>
                <div className="feed-body">
                  <div className="feed-head">
                    <strong>{note ? note.user?.name || note.user?.email || 'Someone' : activityText(a)}</strong>
                    {!note && a.user && <span className="faint"> by {a.user.name || a.user.email}</span>}
                    <span className="faint"> · {ago(a.dateCreated)}</span>
                    {note && (mine || me.user.isAdmin) && editing !== a.id && (
                      <span className="feed-tools">
                        {mine && (
                          <button className="btn xs icon ghost" aria-label="Edit comment" onClick={() => (setEditing(a.id), setDraft(note.data.text))}>
                            <Pencil size={12} />
                          </button>
                        )}
                        <button className="btn xs icon ghost" aria-label="Delete comment" onClick={() => void remove(a.id)}>
                          <Trash2 size={12} />
                        </button>
                      </span>
                    )}
                  </div>
                  {note &&
                    (editing === a.id ? (
                      <div className="feed-edit">
                        <textarea className="composer-in" value={draft} onChange={(e) => setDraft(e.target.value)} rows={3} autoFocus />
                        <div className="composer-bar">
                          <button className="btn ghost sm" onClick={() => setEditing(null)}>
                            Cancel
                          </button>
                          <button className="btn primary sm" onClick={() => void save(a.id)} disabled={!draft.trim()}>
                            Save
                          </button>
                        </div>
                      </div>
                    ) : (
                      <p className="feed-text">{note.data.text}</p>
                    ))}
                </div>
              </motion.li>
            );
          })}
        </AnimatePresence>
      </ol>
    </div>
  );
}

// ---- Linked tickets (Sentry's issue `annotations`) ----------------------------------------------

export interface IssueLink {
  id: string;
  url: string;
  displayName: string;
}

export function IssueLinks({ issueId, links, onChange }: { issueId: string; links: IssueLink[]; onChange: () => void }) {
  const { org } = useProject();
  const [open, setOpen] = useState(false);
  const [url, setUrl] = useState('');
  const [title, setTitle] = useState('');
  const base = `/organizations/${org}/issues/${issueId}/external-links/`;
  async function add(e: FormEvent) {
    e.preventDefault();
    try {
      const l = await api.post<IssueLink>(base, { url: url.trim(), ...(title.trim() ? { title: title.trim() } : {}) });
      toast(`Linked ${l.displayName}`);
      setUrl('');
      setTitle('');
      setOpen(false);
      onChange();
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err), { tone: 'error' });
    }
  }
  async function unlink(l: IssueLink) {
    try {
      await api.del(`${base}${l.id}/`);
      toast(`Unlinked ${l.displayName}`);
      onChange();
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err), { tone: 'error' });
    }
  }
  return (
    <div className="ilinks">
      <AnimatePresence initial={false}>
        {links.map((l) => (
          <motion.span key={l.id} className="ilink" layout initial={{ opacity: 0, scale: 0.9 }} animate={{ opacity: 1, scale: 1 }} exit={{ opacity: 0, scale: 0.9 }}>
            <a href={l.url} target="_blank" rel="noreferrer noopener">
              <ExternalLink size={12} />
              {l.displayName}
            </a>
            <button aria-label={`Unlink ${l.displayName}`} onClick={() => void unlink(l)}>
              <X size={11} />
            </button>
          </motion.span>
        ))}
      </AnimatePresence>
      <Popover.Root open={open} onOpenChange={setOpen}>
        <Popover.Trigger asChild>
          <button className="ilink-add">
            <Link2 size={12} /> Link ticket
          </button>
        </Popover.Trigger>
        <Popover.Portal>
          <Popover.Content className="pop ilink-pop" align="start" sideOffset={6}>
            <form onSubmit={(e) => void add(e)}>
              <label className="field">
                <span className="field-l">Ticket URL</span>
                <input className="input" type="url" required autoFocus value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://github.com/owner/repo/issues/12" />
              </label>
              <label className="field">
                <span className="field-l">
                  Label <span className="faint">· optional</span>
                </span>
                <input className="input" value={title} onChange={(e) => setTitle(e.target.value)} placeholder="Named from the URL for GitHub, GitLab, Jira, Linear" />
              </label>
              <button className="btn primary sm" disabled={!url.trim()}>
                Link
              </button>
            </form>
          </Popover.Content>
        </Popover.Portal>
      </Popover.Root>
    </div>
  );
}
