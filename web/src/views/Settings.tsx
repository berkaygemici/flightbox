import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Bell, Bot, Check as CheckIcon, Filter, Layers, Copy, FileCode2, KeyRound, Plus, Shield, Trash2, UserPlus, Users, Webhook, type LucideIcon } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { type ReactNode, useEffect, useState } from 'react';
import { api, type ApiToken, type ClientKey, type DebugFile, type Member, type Outcome, type ProjectDetail } from '../lib/api';
import { ago, bytes } from '../lib/format';
import { useCopy } from '../lib/hooks';
import { useProject } from '../lib/project';
import { Link } from '../lib/router';
import { useMe } from '../lib/session';
import { toast } from '../components/Toasts';
import { Alerts } from './AlertsSettings';
import { Mcp } from './McpSettings';
import { Check, Empty, Loading, Tip } from '../components/ui';

const TABS: { key: string; label: string; icon: LucideIcon }[] = [
  { key: 'keys', label: 'Client keys', icon: KeyRound },
  { key: 'alerts', label: 'Alerts', icon: Bell },
  { key: 'debug-files', label: 'Debug files', icon: FileCode2 },
  { key: 'grouping', label: 'Issue grouping', icon: Layers },
  { key: 'filters', label: 'Inbound filters', icon: Filter },
  { key: 'project', label: 'Data & privacy', icon: Shield },
  { key: 'mcp', label: 'AI assistants', icon: Bot },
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
          {current.key === 'grouping' && <GroupingRules />}
          {current.key === 'filters' && <InboundFilters />}
          {current.key === 'project' && <DataPrivacy />}
          {current.key === 'mcp' && <Mcp />}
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

// ---- Issue grouping ----------------------------------------------------------------------------

const FP_EXAMPLE = `# Every socket error is one issue, whatever the stack
error.type:System.Net.Sockets.SocketException -> network-error

# Split one issue per scene, named by it
error.type:System.NullReferenceException -> {{ default }}, {{ tags.scene }} title="Null reference in {{ tags.scene }}"`;

const ENH_EXAMPLE = `# Your own plugin code counts as yours
stack.module:MyStudio.* +app

# A wrapper every error passes through says nothing about the error
stack.function:ErrorReporter.Capture -group`;

function GroupingRules() {
  const { api: p } = useProject();
  const me = useMe();
  const qc = useQueryClient();
  const key = ['project-detail', p];
  const q = useQuery({ queryKey: key, queryFn: () => api.get<ProjectDetail & { fingerprintingRules?: string; groupingEnhancements?: string }>(`${p}/`) });
  const [fp, setFp] = useState('');
  const [enh, setEnh] = useState('');
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    setFp(q.data?.fingerprintingRules ?? '');
    setEnh(q.data?.groupingEnhancements ?? '');
  }, [q.data]);
  const dirty = q.data && (fp !== (q.data.fingerprintingRules ?? '') || enh !== (q.data.groupingEnhancements ?? ''));
  async function save(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setErr(null);
    try {
      await api.put(`${p}/`, { fingerprintingRules: fp, groupingEnhancements: enh });
      toast('Grouping rules saved. They apply to new events.');
      void qc.invalidateQueries({ queryKey: key });
    } catch (x) {
      setErr(x instanceof Error ? x.message : String(x));
    } finally {
      setBusy(false);
    }
  }
  return (
    <>
      <Intro title="Issue grouping">
        Events become one issue when their stack (or message) matches. These rules change that for this project, with Sentry’s syntax, so rules you already have carry over. They apply to events from now on.
      </Intro>
      {q.data && (
        <form className="card set-card" onSubmit={(e) => void save(e)}>
          <label className="field">
            <span className="field-l">Fingerprint rules</span>
            <textarea className="input mono rules" rows={7} value={fp} onChange={(e) => setFp(e.target.value)} placeholder={FP_EXAMPLE} disabled={!me.user.isAdmin} spellCheck={false} />
            <span className="field-hint">
              <code>matcher:value … -&gt; fingerprint, …</code>. Matchers: <code>error.type</code>, <code>error.value</code>, <code>message</code>, <code>stack.function</code>, <code>stack.module</code>, <code>stack.abs_path</code>,{' '}
              <code>stack.package</code>, <code>app</code>, <code>level</code>, <code>logger</code>, <code>release</code>, <code>tags.*</code>; <code>!</code> negates. The first match wins over the SDK’s fingerprint;{' '}
              <code>{'{{ default }}'}</code> keeps the normal grouping and splits it further; <code>title=&quot;…&quot;</code> names the issue.
            </span>
          </label>
          <label className="field">
            <span className="field-l">Stack trace rules</span>
            <textarea className="input mono rules" rows={6} value={enh} onChange={(e) => setEnh(e.target.value)} placeholder={ENH_EXAMPLE} disabled={!me.user.isAdmin} spellCheck={false} />
            <span className="field-hint">
              Applied after Sentry’s built-in rules. <code>+app</code> / <code>-app</code> decide which frames are your code; <code>-group</code> / <code>+group</code> take a frame out of (or into) the grouping;{' '}
              <code>^-group</code> / <code>v-group</code> do it for the frames above or below.
            </span>
          </label>
          {err && <p className="login-err">{err}</p>}
          {me.user.isAdmin && (
            <div className="set-actions">
              <button className="btn primary" disabled={busy || !dirty}>
                Save rules
              </button>
            </div>
          )}
        </form>
      )}
    </>
  );
}

// ---- Inbound filters ---------------------------------------------------------------------------

function InboundFilters() {
  const { api: p } = useProject();
  const me = useMe();
  const run = useRun();
  const key = ['project-detail', p];
  const q = useQuery({ queryKey: key, queryFn: () => api.get<ProjectDetail & { settings?: { inbound_filters?: { releases?: string[]; error_messages?: string[] } } }>(`${p}/`) });
  const stats = useQuery({ queryKey: ['stats', p, '30d'], queryFn: () => api.get<Outcome[]>(`${p}/stats/?statsPeriod=30d`) });
  const [releases, setReleases] = useState('');
  const [messages, setMessages] = useState('');
  useEffect(() => {
    const f = q.data?.settings?.inbound_filters;
    setReleases((f?.releases ?? []).join('\n'));
    setMessages((f?.error_messages ?? []).join('\n'));
  }, [q.data]);
  const count = (reason: string) => (stats.data ?? []).filter((o) => o.outcome === 'filtered' && o.reason === reason).reduce((a, o) => a + o.quantity, 0);
  const lines = (s: string) => s.split('\n').map((l) => l.trim()).filter(Boolean);
  return (
    <>
      <Intro title="Inbound filters">
        Events matching a pattern are dropped on arrival: never processed, never stored, and they count against nothing. Patterns use <code>*</code> and <code>?</code> and ignore case, as Sentry's.
      </Intro>
      {q.data && (
        <form
          className="card set-card"
          onSubmit={(e) => {
            e.preventDefault();
            void run(() => api.put(`${p}/`, { settings: { inbound_filters: { releases: lines(releases), error_messages: lines(messages) } } }), 'Filters saved', key);
          }}
        >
          <label className="field">
            <span className="field-l">
              Releases <span className="faint">· {count('release-version').toLocaleString()} filtered in 30 days</span>
            </span>
            <textarea className="input mono" rows={4} value={releases} onChange={(e) => setReleases(e.target.value)} placeholder={'my-game@0.37.*\n*-dev'} disabled={!me.user.isAdmin} />
            <span className="field-hint">One per line: old builds you no longer support, internal builds.</span>
          </label>
          <label className="field">
            <span className="field-l">
              Error messages <span className="faint">· {count('error-message').toLocaleString()} filtered in 30 days</span>
            </span>
            <textarea className="input mono" rows={4} value={messages} onChange={(e) => setMessages(e.target.value)} placeholder={'*SocketException*\n*Dissonance did not connect*'} disabled={!me.user.isAdmin} />
            <span className="field-hint">Matched against the log message and each exception as “Type: value”.</span>
          </label>
          {me.user.isAdmin && (
            <div className="set-actions">
              <button className="btn primary">Save filters</button>
            </div>
          )}
        </form>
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
