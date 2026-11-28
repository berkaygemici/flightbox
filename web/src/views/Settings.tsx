import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Bell, Check as CheckIcon, Copy, FileCode2, KeyRound, Plus, Send, Shield, Trash2, UserPlus, Users, Webhook, type LucideIcon } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { type FormEvent, type ReactNode, useEffect, useState } from 'react';
import { api, type AlertCondition, type AlertRule, type ApiToken, type ClientKey, type DebugFile, type Member, type ProjectDetail } from '../lib/api';
import { ago, bytes } from '../lib/format';
import { useCopy } from '../lib/hooks';
import { useProject } from '../lib/project';
import { Link } from '../lib/router';
import { useMe } from '../lib/session';
import { toast } from '../components/Toasts';
import { Check, Empty, Loading, Tip } from '../components/ui';

const TABS: { key: string; label: string; icon: LucideIcon }[] = [
  { key: 'keys', label: 'Client keys', icon: KeyRound },
  { key: 'alerts', label: 'Alerts', icon: Bell },
  { key: 'debug-files', label: 'Debug files', icon: FileCode2 },
  { key: 'project', label: 'Data & privacy', icon: Shield },
  { key: 'members', label: 'Members', icon: Users },
  { key: 'tokens', label: 'API tokens', icon: Webhook },
];

/** Runs an API call, reports the outcome as a toast, and refreshes the given query. */
function useRun() {
  const qc = useQueryClient();
  return async (f: () => Promise<unknown>, ok: string | null, refresh: unknown[]) => {
    try {
      await f();
      if (ok) toast(ok);
      await qc.invalidateQueries({ queryKey: refresh });
      return true;
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
      return false;
    }
  };
}

export function Settings({ tab }: { tab: string }) {
  const { base, project } = useProject();
  const current = TABS.find((t) => t.key === tab) ?? TABS[0];
  return (
    <div className="page settings">
      <header className="page-head">
        <div>
          <h1 className="page-title">Settings</h1>
          <p className="page-sub">{project.name}</p>
        </div>
      </header>
      <div className="set-wrap">
        <nav className="set-nav">
          {TABS.map((t) => {
            const Icon = t.icon;
            const on = t.key === current.key;
            return (
              <Link key={t.key} href={`${base}/settings/${t.key}`} replace className={`set-link ${on ? 'on' : ''}`}>
                {on && <motion.span layoutId="set-ind" className="set-ind" transition={{ type: 'spring', stiffness: 520, damping: 42 }} />}
                <Icon size={15} />
                <span>{t.label}</span>
              </Link>
            );
          })}
        </nav>
        <motion.section key={current.key} className="set-body" initial={{ opacity: 0, x: 6 }} animate={{ opacity: 1, x: 0 }} transition={{ duration: 0.22, ease: [0.22, 1, 0.36, 1] }}>
          {current.key === 'keys' && <Keys />}
          {current.key === 'alerts' && <Alerts />}
          {current.key === 'debug-files' && <DebugFiles />}
          {current.key === 'project' && <DataPrivacy />}
          {current.key === 'members' && <Members />}
          {current.key === 'tokens' && <Tokens />}
        </motion.section>
      </div>
    </div>
  );
}

function Intro({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="set-intro">
      <h2>{title}</h2>
      <p>{children}</p>
    </div>
  );
}

function CopyField({ label, value, hint }: { label: string; value: string; hint?: ReactNode }) {
  const [copied, copy] = useCopy();
  return (
    <div className="field">
      <span className="field-l">{label}</span>
      <div className="copyrow">
        <input className="input mono" readOnly value={value} onFocus={(e) => e.target.select()} />
        <button type="button" className={`btn ${copied === value ? 'copied' : ''}`} onClick={() => copy(value)}>
          <AnimatePresence mode="popLayout" initial={false}>
            {copied === value ? (
              <motion.span key="y" className="copy-in" initial={{ opacity: 0, scale: 0.6 }} animate={{ opacity: 1, scale: 1 }} exit={{ opacity: 0 }}>
                <CheckIcon size={14} /> Copied
              </motion.span>
            ) : (
              <motion.span key="n" className="copy-in" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
                <Copy size={14} /> Copy
              </motion.span>
            )}
          </AnimatePresence>
        </button>
      </div>
      {hint && <span className="field-hint">{hint}</span>}
    </div>
  );
}

// ---- Client keys -------------------------------------------------------------------------------

function Keys() {
  const { api: p } = useProject();
  const me = useMe();
  const run = useRun();
  const key = ['keys', p];
  const q = useQuery({ queryKey: key, queryFn: () => api.get<ClientKey[]>(`${p}/keys/`) });
  return (
    <>
      <Intro title="Client keys">Put the DSN into the game’s Sentry options (Tools → Sentry → DSN). Nothing else in the client changes.</Intro>
      {q.isLoading && <Loading />}
      {q.data?.map((k) => (
        <div key={k.id} className="card set-card">
          <div className="set-card-h">
            <strong>{k.name}</strong>
            {k.isActive ? <span className="badge good">Active</span> : <span className="badge outline">Disabled</span>}
            <span className="faint grow">created {ago(k.dateCreated)}</span>
            {me.user.isAdmin && (
              <button className={`btn sm ${k.isActive ? 'danger' : ''}`} onClick={() => void run(() => api.put(`${p}/keys/${k.id}/`, { isActive: !k.isActive }), k.isActive ? 'Key disabled' : 'Key enabled', key)}>
                {k.isActive ? 'Disable' : 'Enable'}
              </button>
            )}
          </div>
          <CopyField label="DSN" value={k.dsn.public} hint="Sentry Unity SDK, sentry-native and sentry-dotnet all take this." />
          <CopyField label="Minidump endpoint" value={k.dsn.minidump} hint="For crashpad or Breakpad uploads that do not go through the SDK." />
          {me.user.isAdmin && <RateLimit k={k} onSave={(body) => run(() => api.put(`${p}/keys/${k.id}/`, body), 'Rate limit saved', key)} />}
        </div>
      ))}
      {me.user.isAdmin && (
        <div>
          <button className="btn" onClick={() => void run(() => api.post(`${p}/keys/`, { name: 'New key' }), 'Key created', key)}>
            <Plus size={14} /> New key
          </button>
        </div>
      )}
    </>
  );
}

function RateLimit({ k, onSave }: { k: ClientKey; onSave: (body: unknown) => Promise<unknown> }) {
  const [count, setCount] = useState(k.rateLimit?.count ? String(k.rateLimit.count) : '');
  const [win, setWin] = useState(String(k.rateLimit?.window ?? 60));
  return (
    <form
      className="set-line"
      onSubmit={(e) => {
        e.preventDefault();
        const c = Number(count);
        void onSave({ rateLimit: c > 0 ? { count: c, window: Number(win) } : null });
      }}
    >
      <span className="field-l">Rate limit</span>
      <input className="input num-in" type="number" min="0" placeholder="none" value={count} onChange={(e) => setCount(e.target.value)} />
      <span className="faint">events per</span>
      <select className="input" value={win} onChange={(e) => setWin(e.target.value)}>
        <option value="60">minute</option>
        <option value="3600">hour</option>
        <option value="86400">day</option>
      </select>
      <button className="btn sm">Save</button>
      <span className="faint small">The SDK gets a 429 with Retry-After and backs off, like Sentry.</span>
    </form>
  );
}

// ---- Alerts --------------------------------------------------------------------------------------

function describe(c: AlertCondition): string {
  switch (c.type) {
    case 'new_issue':
      return 'New issue';
    case 'regression':
      return 'Regression';
    case 'fatal':
      return 'Crash';
    case 'frequency':
      return `${c.count}+ events in ${c.window_minutes} min`;
    case 'crash_free_drop':
      return `Crash-free below ${c.threshold}%`;
    default:
      return c.type;
  }
}

function Alerts() {
  const { api: p } = useProject();
  const run = useRun();
  const key = ['alert-rules', p];
  const q = useQuery({ queryKey: key, queryFn: () => api.get<AlertRule[]>(`${p}/alert-rules/`) });
  const [form, setForm] = useState({ name: 'Crashes and regressions', webhook: '', newIssue: true, regression: true, fatal: true, freq: false, freqCount: 100, freqWindow: 60, health: false, threshold: 99.5, envs: '' });
  const [open, setOpen] = useState(false);
  const set = (patch: Partial<typeof form>) => setForm((f) => ({ ...f, ...patch }));

  function body() {
    const conditions: AlertCondition[] = [];
    if (form.newIssue) conditions.push({ type: 'new_issue' });
    if (form.regression) conditions.push({ type: 'regression' });
    if (form.fatal) conditions.push({ type: 'fatal' });
    if (form.freq) conditions.push({ type: 'frequency', count: Number(form.freqCount), window_minutes: Number(form.freqWindow) });
    if (form.health) conditions.push({ type: 'crash_free_drop', threshold: Number(form.threshold), window_minutes: 60, min_sessions: 20 });
    const envs = form.envs.split(',').map((s) => s.trim()).filter(Boolean);
    return { name: form.name, conditions, filters: envs.length ? { environment: envs } : {}, actions: [{ type: 'discord', webhook_url: form.webhook }], frequency_minutes: 30 };
  }
  async function submit(e: FormEvent) {
    e.preventDefault();
    if (await run(() => api.post(`${p}/alert-rules/`, body()), 'Rule created', key)) setOpen(false);
  }

  return (
    <>
      <Intro title="Alerts">Rules post to a Discord channel through its webhook. A rule fires at most once every 30 minutes per issue.</Intro>
      {q.isLoading && <Loading />}
      {q.data && q.data.length === 0 && !open && (
        <div className="card">
          <Empty title="No alert rules" icon={<Bell size={18} />} action={<button className="btn primary" onClick={() => setOpen(true)}><Plus size={14} /> New rule</button>}>
            Get a Discord message when the game crashes, a new error shows up, or a fixed one comes back.
          </Empty>
        </div>
      )}
      {q.data && q.data.length > 0 && (
        <div className="card set-list">
          {q.data.map((r) => (
            <div key={r.id} className="set-item">
              <span className="set-item-ic">
                <Bell size={15} />
              </span>
              <div className="set-item-t">
                <strong>{r.name}</strong>
                <div className="chips">
                  {r.conditions.map((c, i) => (
                    <span key={i} className="badge outline">
                      {describe(c)}
                    </span>
                  ))}
                </div>
                <div className="faint small">
                  {r.filters?.environment?.length ? `Only ${r.filters.environment.join(', ')}` : 'All environments'} · last fired {r.lastFired ? ago(r.lastFired) : 'never'}
                </div>
              </div>
              <Tip label="Post a test message to the webhook">
                <button className="btn sm" onClick={() => void run(() => api.post(`${p}/alert-rules/${r.id}/test/`), 'Test message sent', key)}>
                  <Send size={13} /> Test
                </button>
              </Tip>
              <Tip label="Delete rule">
                <button className="btn sm icon danger" aria-label="Delete rule" onClick={() => window.confirm(`Delete “${r.name}”?`) && void run(() => api.del(`${p}/alert-rules/${r.id}/`), 'Rule deleted', key)}>
                  <Trash2 size={14} />
                </button>
              </Tip>
            </div>
          ))}
        </div>
      )}
      {q.data && q.data.length > 0 && !open && (
        <div>
          <button className="btn" onClick={() => setOpen(true)}>
            <Plus size={14} /> New rule
          </button>
        </div>
      )}
      <AnimatePresence>
        {open && (
          <motion.form
            className="card set-card"
            onSubmit={submit}
            initial={{ opacity: 0, y: 8 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: 4, transition: { duration: 0.12 } }}
          >
            <div className="set-card-h">
              <strong>New rule</strong>
            </div>
            <label className="field">
              <span className="field-l">Name</span>
              <input className="input" value={form.name} onChange={(e) => set({ name: e.target.value })} required />
            </label>
            <label className="field">
              <span className="field-l">Discord webhook URL</span>
              <input className="input mono" value={form.webhook} onChange={(e) => set({ webhook: e.target.value })} placeholder="https://discord.com/api/webhooks/…" required />
              <span className="field-hint">Channel settings → Integrations → Webhooks → Copy webhook URL.</span>
            </label>
            <div className="field">
              <span className="field-l">Fire when</span>
              <div className="conds">
                <Cond checked={form.fatal} onChange={(v) => set({ fatal: v })}>The game crashes</Cond>
                <Cond checked={form.newIssue} onChange={(v) => set({ newIssue: v })}>A new issue appears</Cond>
                <Cond checked={form.regression} onChange={(v) => set({ regression: v })}>A resolved issue comes back</Cond>
                <Cond checked={form.freq} onChange={(v) => set({ freq: v })}>
                  More than <input className="input num-in" type="number" value={form.freqCount} onChange={(e) => set({ freqCount: Number(e.target.value) })} /> events in{' '}
                  <input className="input num-in" type="number" value={form.freqWindow} onChange={(e) => set({ freqWindow: Number(e.target.value) })} /> minutes
                </Cond>
                <Cond checked={form.health} onChange={(v) => set({ health: v })}>
                  Crash-free sessions drop below <input className="input num-in" type="number" step="0.1" value={form.threshold} onChange={(e) => set({ threshold: Number(e.target.value) })} /> %
                </Cond>
              </div>
            </div>
            <label className="field">
              <span className="field-l">Only these environments</span>
              <input className="input" value={form.envs} onChange={(e) => set({ envs: e.target.value })} placeholder="demo, production" />
              <span className="field-hint">Comma separated; empty means all.</span>
            </label>
            <div className="set-actions">
              <button className="btn primary">Create rule</button>
              <button type="button" className="btn ghost" onClick={() => setOpen(false)}>
                Cancel
              </button>
            </div>
          </motion.form>
        )}
      </AnimatePresence>
    </>
  );
}

function Cond({ checked, onChange, children }: { checked: boolean; onChange: (v: boolean) => void; children: ReactNode }) {
  return (
    <div className={`cond ${checked ? 'on' : ''}`} onClick={(e) => (e.target as HTMLElement).tagName !== 'INPUT' && onChange(!checked)}>
      <Check checked={checked} onChange={onChange} />
      <span>{children}</span>
    </div>
  );
}

// ---- Debug files -------------------------------------------------------------------------------

function DebugFiles() {
  const { api: p } = useProject();
  const me = useMe();
  const run = useRun();
  const key = ['difs', p];
  const q = useQuery({ queryKey: key, queryFn: () => api.get<DebugFile[]>(`${p}/files/dsyms/`) });
  return (
    <>
      <Intro title="Debug files">
        The build uploads them with <code>sentry-cli debug-files upload --wait</code>. Unity’s engine symbols and Microsoft’s system symbols come from their public symbol servers.
      </Intro>
      {q.isLoading && <Loading />}
      {q.data && q.data.length === 0 && (
        <div className="card">
          <Empty title="No debug files yet" icon={<FileCode2 size={18} />}>
            They appear after the first build upload. Events that arrived before their symbols are processed again when the symbols land.
          </Empty>
        </div>
      )}
      {q.data && q.data.length > 0 && (
        <div className="card set-list">
          {q.data.map((d) => (
            <div key={d.id} className="set-item">
              <span className="set-item-ic">
                <FileCode2 size={15} />
              </span>
              <div className="set-item-t">
                <strong className="mono">{d.objectName}</strong>
                <div className="faint small mono">{d.debugId}</div>
              </div>
              <span className="badge outline">
                {d.symbolType}
                {d.cpuName && d.cpuName !== 'unknown' ? ` · ${d.cpuName}` : ''}
              </span>
              <span className="faint small">{d.data?.features?.join(', ')}</span>
              {d.size ? <span className="faint small num">{bytes(d.size)}</span> : null}
              <span className="faint small">{ago(d.dateCreated)}</span>
              {me.user.isAdmin && (
                <Tip label="Delete">
                  <button className="btn sm icon danger" aria-label="Delete debug file" onClick={() => window.confirm(`Delete ${d.objectName}?`) && void run(() => api.del(`${p}/files/dsyms/?id=${encodeURIComponent(d.id)}`), 'Deleted', key)}>
                    <Trash2 size={14} />
                  </button>
                </Tip>
              )}
            </div>
          ))}
        </div>
      )}
    </>
  );
}

// ---- Data & privacy ----------------------------------------------------------------------------

function DataPrivacy() {
  const { api: p } = useProject();
  const me = useMe();
  const run = useRun();
  const key = ['project-detail', p];
  const q = useQuery({ queryKey: key, queryFn: () => api.get<ProjectDetail>(`${p}/`) });
  const [ret, setRet] = useState({ events: 90, dumps: 30 });
  useEffect(() => {
    if (q.data) setRet({ events: q.data.eventRetentionDays, dumps: q.data.minidumpRetentionDays });
  }, [q.data]);
  return (
    <>
      <Intro title="Data & privacy">
        Player IP addresses, user names in file paths, machine names and secrets in known keys are scrubbed before anything is stored. Minidumps hold pieces of a player’s memory, so they expire before the events.
      </Intro>
      {q.isLoading && <Loading />}
      {q.data && (
        <form
          className="card set-card"
          onSubmit={(e) => {
            e.preventDefault();
            void run(() => api.put(`${p}/`, { eventRetentionDays: Number(ret.events), minidumpRetentionDays: Number(ret.dumps) }), 'Retention saved', key);
          }}
        >
          <div className="set-card-h">
            <strong>Retention</strong>
          </div>
          <div className="grid2">
            <label className="field">
              <span className="field-l">Keep events for</span>
              <span className="suffix">
                <input className="input num-in" type="number" min={1} max={3650} value={ret.events} onChange={(e) => setRet({ ...ret, events: Number(e.target.value) })} disabled={!me.user.isAdmin} />
                days
              </span>
            </label>
            <label className="field">
              <span className="field-l">Keep minidumps for</span>
              <span className="suffix">
                <input className="input num-in" type="number" min={1} max={3650} value={ret.dumps} onChange={(e) => setRet({ ...ret, dumps: Number(e.target.value) })} disabled={!me.user.isAdmin} />
                days
              </span>
            </label>
          </div>
          {me.user.isAdmin && (
            <div className="set-actions">
              <button className="btn primary">Save</button>
            </div>
          )}
        </form>
      )}
    </>
  );
}

// ---- Members -----------------------------------------------------------------------------------

function Members() {
  const { org } = useProject();
  const me = useMe();
  const run = useRun();
  const key = ['members', org];
  const q = useQuery({ queryKey: key, queryFn: () => api.get<Member[]>(`/organizations/${org}/members/`) });
  const [m, setM] = useState({ email: '', name: '', password: '', isAdmin: false });
  return (
    <>
      <Intro title="Members">Everyone who can sign in to this organization. Admins manage keys, members and retention, and can download minidumps.</Intro>
      {q.isLoading && <Loading />}
      {q.data && (
        <div className="card set-list">
          {q.data.map((x) => (
            <div key={x.id} className="set-item">
              <span className="avatar">{(x.name || x.email).slice(0, 1).toUpperCase()}</span>
              <div className="set-item-t">
                <strong>
                  {x.name || x.email}
                  {x.id === me.user.id && <span className="faint"> (you)</span>}
                </strong>
                <div className="faint small">{x.email}</div>
              </div>
              <span className={`badge ${x.isAdmin ? 'new' : 'outline'}`}>{x.isAdmin ? 'Admin' : 'Member'}</span>
              <span className="faint small">joined {ago(x.dateJoined)}</span>
              {me.user.isAdmin && x.id !== me.user.id && (
                <Tip label="Remove member">
                  <button className="btn sm icon danger" aria-label="Remove member" onClick={() => window.confirm(`Remove ${x.email}?`) && void run(() => api.del(`/organizations/${org}/members/${x.id}/`), 'Member removed', key)}>
                    <Trash2 size={14} />
                  </button>
                </Tip>
              )}
            </div>
          ))}
        </div>
      )}
      {me.user.isAdmin && (
        <form
          className="card set-card"
          onSubmit={async (e) => {
            e.preventDefault();
            if (await run(() => api.post(`/organizations/${org}/members/`, m), `Added ${m.email}`, key)) setM({ email: '', name: '', password: '', isAdmin: false });
          }}
        >
          <div className="set-card-h">
            <UserPlus size={15} className="faint" />
            <strong>Add member</strong>
          </div>
          <div className="grid2">
            <label className="field">
              <span className="field-l">Email</span>
              <input className="input" type="email" required value={m.email} onChange={(e) => setM({ ...m, email: e.target.value })} />
            </label>
            <label className="field">
              <span className="field-l">Name</span>
              <input className="input" value={m.name} onChange={(e) => setM({ ...m, name: e.target.value })} />
            </label>
            <label className="field">
              <span className="field-l">Password</span>
              <input className="input" type="password" required minLength={10} autoComplete="new-password" value={m.password} onChange={(e) => setM({ ...m, password: e.target.value })} />
            </label>
            <div className="field">
              <span className="field-l">Role</span>
              <div className="cond-inline" onClick={() => setM({ ...m, isAdmin: !m.isAdmin })}>
                <Check checked={m.isAdmin} onChange={(v) => setM({ ...m, isAdmin: v })} /> Admin
              </div>
            </div>
          </div>
          <div className="set-actions">
            <button className="btn primary">Add member</button>
          </div>
        </form>
      )}
    </>
  );
}

// ---- Tokens ------------------------------------------------------------------------------------

function Tokens() {
  const { org } = useProject();
  const me = useMe();
  const run = useRun();
  const key = ['tokens'];
  const q = useQuery({ queryKey: key, queryFn: () => api.get<ApiToken[]>('/api-tokens/') });
  const [name, setName] = useState('');
  const [fresh, setFresh] = useState<{ label: string; token: string } | null>(null);
  return (
    <>
      <Intro title="API tokens">
        <code>sentry-cli</code> uses a token to upload debug files and create releases. Set it as <code>SENTRY_AUTH_TOKEN</code> on the build machine, with <code>--url</code> pointing here.
      </Intro>
      <AnimatePresence>
        {fresh && (
          <motion.div className="card set-card fresh-token" initial={{ opacity: 0, scale: 0.98 }} animate={{ opacity: 1, scale: 1 }} exit={{ opacity: 0 }}>
            <CopyField label={fresh.label} value={fresh.token} hint="Copy it now. It is shown only once." />
            <div>
              <button className="btn sm ghost" onClick={() => setFresh(null)}>
                Done
              </button>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
      {q.data && q.data.length > 0 && (
        <div className="card set-list">
          {q.data.map((t) => (
            <div key={t.id} className="set-item">
              <span className="set-item-ic">
                <Webhook size={15} />
              </span>
              <div className="set-item-t">
                <strong>{t.name || 'Unnamed token'}</strong>
                <div className="faint small mono">{t.tokenLastCharacters}</div>
              </div>
              <span className="faint small">{t.lastUsed ? `used ${ago(t.lastUsed)}` : 'never used'}</span>
              <span className="faint small">created {ago(t.dateCreated)}</span>
              <Tip label="Revoke">
                <button className="btn sm icon danger" aria-label="Revoke token" onClick={() => window.confirm('Revoke this token? Builds using it stop working.') && void run(() => api.del(`/api-tokens/${t.id}/`), 'Token revoked', key)}>
                  <Trash2 size={14} />
                </button>
              </Tip>
            </div>
          ))}
        </div>
      )}
      <form
        className="card set-card"
        onSubmit={async (e) => {
          e.preventDefault();
          try {
            const t = await api.post<{ token: string }>('/api-tokens/', { name: name || 'token' });
            setFresh({ label: 'New personal token', token: t.token });
            setName('');
            toast('Token created');
            void q.refetch();
          } catch (err) {
            toast(err instanceof Error ? err.message : String(err), { tone: 'error' });
          }
        }}
      >
        <div className="set-card-h">
          <strong>New personal token</strong>
        </div>
        <div className="set-line">
          <input className="input" placeholder="Name, e.g. build machine" value={name} onChange={(e) => setName(e.target.value)} style={{ flex: 1 }} />
          <button className="btn primary">Create token</button>
        </div>
      </form>
      {me.user.isAdmin && (
        <div className="card set-card">
          <div className="set-card-h">
            <strong>Organization token</strong>
          </div>
          <p className="faint small" style={{ marginTop: -4 }}>
            For CI: it can upload debug files and manage releases, and it carries the server URL, so <code>sentry-cli</code> needs no <code>--url</code>.
          </p>
          <div>
            <button
              className="btn"
              onClick={async () => {
                try {
                  const t = await api.post<{ token: string }>(`/organizations/${org}/org-auth-tokens/`, { name: 'CI' });
                  setFresh({ label: 'New organization token', token: t.token });
                } catch (err) {
                  toast(err instanceof Error ? err.message : String(err), { tone: 'error' });
                }
              }}
            >
              <Plus size={14} /> Create organization token
            </button>
          </div>
        </div>
      )}
    </>
  );
}
