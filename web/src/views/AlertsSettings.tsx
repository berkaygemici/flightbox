import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Bell, ChevronRight, Pencil, Plus, Send, Trash2, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { type FormEvent, type ReactNode, useState } from 'react';
import { api, type AlertCondition, type AlertRule } from '../lib/api';
import { ago } from '../lib/format';
import { useProject } from '../lib/project';
import { useMe } from '../lib/session';
import { toast } from '../components/Toasts';
import { Check, Empty, Loading, Menu, MenuItem, Tip } from '../components/ui';

// ---- Channels ------------------------------------------------------------------------------------

interface Field {
  key: string;
  label: string;
  placeholder?: string;
  mono?: boolean;
  optional?: boolean;
  /** A fixed set of values: shown as a select. */
  options?: { value: string; label: string }[];
}
interface ChannelMeta {
  label: string;
  color: string;
  fields: Field[];
  help: ReactNode;
}

export const CHANNELS: Record<string, ChannelMeta> = {
  email: {
    label: 'Email',
    color: '#e8590c',
    fields: [{ key: 'to', label: 'To', placeholder: 'oncall@studio.com, lead@studio.com' }],
    help: (
      <>
        One message per address, up to 20. The server sends it through <code>FLIGHTBOX_SMTP_URL</code>; use “Send test” to check it is set up.
      </>
    ),
  },
  discord: {
    label: 'Discord',
    color: '#5865f2',
    fields: [{ key: 'webhook_url', label: 'Webhook URL', placeholder: 'https://discord.com/api/webhooks/…', mono: true }],
    help: <>Channel settings → Integrations → Webhooks → New Webhook → Copy Webhook URL.</>,
  },
  slack: {
    label: 'Slack',
    color: '#4a154b',
    fields: [{ key: 'webhook_url', label: 'Webhook URL', placeholder: 'https://hooks.slack.com/services/…', mono: true }],
    help: <>Create a Slack app with Incoming Webhooks turned on, add one for the channel, and copy its URL.</>,
  },
  msteams: {
    label: 'Microsoft Teams',
    color: '#4b53bc',
    fields: [{ key: 'webhook_url', label: 'Workflow URL', placeholder: 'https://…logic.azure.com/workflows/…', mono: true }],
    help: <>In the channel: Workflows → “Post to a channel when a webhook request is received” → copy the URL it gives.</>,
  },
  googlechat: {
    label: 'Google Chat',
    color: '#1a73e8',
    fields: [{ key: 'webhook_url', label: 'Webhook URL', placeholder: 'https://chat.googleapis.com/v1/spaces/…', mono: true }],
    help: <>In the space: Apps &amp; integrations → Webhooks → Add webhook → copy the URL.</>,
  },
  mattermost: {
    label: 'Mattermost',
    color: '#1e325c',
    fields: [{ key: 'webhook_url', label: 'Webhook URL', placeholder: 'https://chat.example.com/hooks/…', mono: true }],
    help: <>Integrations → Incoming Webhooks → Add Incoming Webhook → copy the URL. Rocket.Chat’s Slack-compatible webhooks work too.</>,
  },
  telegram: {
    label: 'Telegram',
    color: '#229ed9',
    fields: [
      { key: 'bot_token', label: 'Bot token', placeholder: '123456:ABC-DEF…', mono: true },
      { key: 'chat_id', label: 'Chat id', placeholder: '-1001234567890', mono: true },
    ],
    help: <>Create a bot with @BotFather, add it to the group, and use the group’s chat id (it starts with -100 for supergroups).</>,
  },
  pagerduty: {
    label: 'PagerDuty',
    color: '#06ac38',
    fields: [
      { key: 'routing_key', label: 'Integration key', placeholder: '32 characters', mono: true },
      {
        key: 'severity',
        label: 'Severity',
        optional: true,
        options: [
          { value: 'default', label: 'From the event level (fatal → critical)' },
          { value: 'critical', label: 'Critical' },
          { value: 'error', label: 'Error' },
          { value: 'warning', label: 'Warning' },
          { value: 'info', label: 'Info' },
        ],
      },
    ],
    help: (
      <>
        On the PagerDuty service: Integrations → Add an integration → <b>Events API V2</b> → copy the Integration Key. Repeats of one issue go to one incident.
      </>
    ),
  },
  webhook: {
    label: 'Webhook',
    color: '#18181b',
    fields: [
      { key: 'url', label: 'URL', placeholder: 'https://example.com/flightbox', mono: true },
      { key: 'secret', label: 'Signing secret', placeholder: 'leave empty to generate one (shown here after saving)', mono: true, optional: true },
    ],
    help: (
      <>
        A signed JSON POST to your own server, in the shape Sentry’s webhooks use: check <code>Sentry-Hook-Signature</code> (HMAC-SHA256 of the body with the secret).
      </>
    ),
  },
};

export function ChannelDot({ type }: { type: string }) {
  return <span className="ch-dot" style={{ background: CHANNELS[type]?.color ?? 'var(--ink-3)' }} />;
}

type Action = Record<string, unknown> & { type: string; headers?: Record<string, string> };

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

// ---- Rule list -----------------------------------------------------------------------------------

export function Alerts() {
  const { api: p } = useProject();
  const me = useMe();
  const qc = useQueryClient();
  const key = ['alert-rules', p];
  const q = useQuery({ queryKey: key, queryFn: () => api.get<AlertRule[]>(`${p}/alert-rules/`), refetchInterval: 30_000 });
  const [editing, setEditing] = useState<AlertRule | 'new' | null>(null);
  const [open, setOpen] = useState<string | null>(null);
  const canWrite = me.scopes.includes('project:write');

  async function test(r: AlertRule) {
    try {
      const res = await api.post<{ sent: boolean; results: { channel: string; target: string; ok: boolean; status: number | null; error: string | null }[] }>(`${p}/alert-rules/${r.id}/test/`);
      if (res.sent) toast(`Test sent to ${res.results.length === 1 ? CHANNELS[res.results[0].channel]?.label ?? res.results[0].channel : `${res.results.length} destinations`}`);
      else {
        const bad = res.results.filter((x) => !x.ok);
        toast(`${bad.map((b) => CHANNELS[b.channel]?.label ?? b.channel).join(', ')}: ${bad[0].error ?? 'failed'}`, { tone: 'error', ms: 6000 });
      }
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    }
    void qc.invalidateQueries({ queryKey: key });
    void qc.invalidateQueries({ queryKey: ['deliveries', p, r.id] });
  }

  async function remove(r: AlertRule) {
    if (!window.confirm(`Delete “${r.name}”?`)) return;
    try {
      await api.del(`${p}/alert-rules/${r.id}/`);
      toast('Rule deleted');
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    }
    void qc.invalidateQueries({ queryKey: key });
  }

  async function toggle(r: AlertRule & { enabled?: boolean }) {
    try {
      await api.put(`${p}/alert-rules/${r.id}/`, { ...r, enabled: !r.enabled });
      toast(r.enabled ? 'Rule paused' : 'Rule turned on');
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    }
    void qc.invalidateQueries({ queryKey: key });
  }

  return (
    <>
      <div className="set-intro">
        <h2>Alerts</h2>
        <p>Get told when the game crashes, a new error shows up, or a fixed one comes back: by email, in Discord, Slack, Teams, Google Chat, Mattermost or Telegram, as a PagerDuty incident, or on your own server. A rule fires at most once per issue in its interval.</p>
      </div>
      {q.isLoading && <Loading />}
      {q.data && q.data.length === 0 && !editing && (
        <div className="card">
          <Empty
            title="No alert rules"
            icon={<Bell size={18} />}
            action={
              canWrite && (
                <button className="btn primary" onClick={() => setEditing('new')}>
                  <Plus size={14} /> New rule
                </button>
              )
            }
          >
            A rule says when to alert and where to send it.
          </Empty>
        </div>
      )}
      {q.data && q.data.length > 0 && (
        <div className="card set-list">
          {q.data.map((r) => {
            const rule = r as AlertRule & { enabled?: boolean; lastDelivery?: { ok: boolean; status: number | null; error: string | null; date: string; test: number } | null };
            const ld = rule.lastDelivery;
            return (
              <div key={r.id} className={`rule ${rule.enabled === false ? 'off' : ''}`}>
                <div className="set-item">
                  <span className="set-item-ic">
                    <Bell size={15} />
                  </span>
                  <div className="set-item-t">
                    <strong>
                      {r.name}
                      {rule.enabled === false && <span className="badge outline" style={{ marginLeft: 8 }}>Paused</span>}
                    </strong>
                    <div className="chips">
                      {r.conditions.map((c, i) => (
                        <span key={i} className="badge outline">
                          {describe(c)}
                        </span>
                      ))}
                      <span className="faint small">→</span>
                      {(r.actions as Action[]).map((a, i) => (
                        <span key={i} className="badge outline">
                          <ChannelDot type={a.type} />
                          {CHANNELS[a.type]?.label ?? a.type}
                        </span>
                      ))}
                    </div>
                    <div className="faint small">
                      {r.filters?.environment?.length ? `Only ${r.filters.environment.join(', ')}` : 'All environments'} · last fired {r.lastFired ? ago(r.lastFired) : 'never'}
                      {ld && (
                        <>
                          {' · '}
                          <span className={ld.ok ? 'health-good' : 'health-bad'}>
                            {ld.ok ? 'delivered' : `failed${ld.status ? ` (HTTP ${ld.status})` : ''}`} {ago(ld.date)}
                            {ld.test ? ' (test)' : ''}
                          </span>
                        </>
                      )}
                    </div>
                  </div>
                  {canWrite && (
                    <>
                      <Tip label="Send a test alert to every destination">
                        <button className="btn sm" onClick={() => void test(r)}>
                          <Send size={13} /> Test
                        </button>
                      </Tip>
                      <Tip label={rule.enabled === false ? 'Turn on' : 'Pause'}>
                        <label className="switch">
                          <input type="checkbox" checked={rule.enabled !== false} onChange={() => void toggle(rule)} />
                          <span className="switch-track" />
                        </label>
                      </Tip>
                      <Tip label="Edit">
                        <button className="btn sm icon" aria-label="Edit rule" onClick={() => setEditing(r)}>
                          <Pencil size={13} />
                        </button>
                      </Tip>
                      <Tip label="Delete">
                        <button className="btn sm icon danger" aria-label="Delete rule" onClick={() => void remove(r)}>
                          <Trash2 size={14} />
                        </button>
                      </Tip>
                    </>
                  )}
                </div>
                <button className="rule-log-btn" onClick={() => setOpen(open === r.id ? null : r.id)} aria-expanded={open === r.id}>
                  <motion.span animate={{ rotate: open === r.id ? 90 : 0 }} className="fold-chev">
                    <ChevronRight size={12} />
                  </motion.span>
                  Deliveries
                </button>
                <AnimatePresence initial={false}>
                  {open === r.id && (
                    <motion.div initial={{ height: 0, opacity: 0 }} animate={{ height: 'auto', opacity: 1 }} exit={{ height: 0, opacity: 0 }} style={{ overflow: 'hidden' }}>
                      <Deliveries ruleId={r.id} />
                    </motion.div>
                  )}
                </AnimatePresence>
              </div>
            );
          })}
        </div>
      )}
      {q.data && q.data.length > 0 && !editing && canWrite && (
        <div>
          <button className="btn" onClick={() => setEditing('new')}>
            <Plus size={14} /> New rule
          </button>
        </div>
      )}
      <AnimatePresence>
        {editing && (
          <RuleForm
            key={editing === 'new' ? 'new' : editing.id}
            rule={editing === 'new' ? null : editing}
            onDone={() => {
              setEditing(null);
              void qc.invalidateQueries({ queryKey: key });
            }}
          />
        )}
      </AnimatePresence>
    </>
  );
}

function Deliveries({ ruleId }: { ruleId: string }) {
  const { api: p } = useProject();
  const q = useQuery({
    queryKey: ['deliveries', p, ruleId],
    queryFn: () =>
      api.get<{ id: string; channel: string; target: string; title: string; status: number | null; error: string | null; ok: boolean; attempts: number; durationMs: number; test: boolean; dateCreated: string }[]>(
        `${p}/alert-rules/${ruleId}/deliveries/`,
      ),
    refetchInterval: 15_000,
  });
  if (q.isLoading) return <Loading />;
  if (!q.data?.length) return <p className="faint small deliv-empty">Nothing sent yet. Use Test to try the destinations.</p>;
  return (
    <div className="deliv">
      {q.data.map((d) => (
        <div key={d.id} className="deliv-row">
          <span className={`deliv-dot ${d.ok ? 'ok' : 'bad'}`} />
          <span className="deliv-ch">
            <ChannelDot type={d.channel} />
            {CHANNELS[d.channel]?.label ?? d.channel}
          </span>
          <span className="mono faint deliv-target">{d.target}</span>
          <span className="deliv-title">
            {d.test && <span className="badge outline">test</span>} {d.title}
          </span>
          <span className={`num ${d.ok ? 'faint' : 'health-bad'}`} title={d.error ?? undefined}>
            {d.status ? `HTTP ${d.status}` : d.ok ? 'sent' : 'no answer'}
            {d.attempts > 1 ? ` · ${d.attempts} tries` : ''}
          </span>
          <span className="faint num">{ago(d.dateCreated)}</span>
          {!d.ok && d.error && <span className="deliv-err mono">{d.error}</span>}
        </div>
      ))}
    </div>
  );
}

// ---- Rule form -----------------------------------------------------------------------------------

function RuleForm({ rule, onDone }: { rule: AlertRule | null; onDone: () => void }) {
  const { api: p } = useProject();
  const cond = (t: string) => rule?.conditions.find((c) => c.type === t);
  const [form, setForm] = useState({
    name: rule?.name ?? 'Crashes and regressions',
    newIssue: rule ? !!cond('new_issue') : true,
    regression: rule ? !!cond('regression') : true,
    fatal: rule ? !!cond('fatal') : true,
    freq: !!cond('frequency'),
    freqCount: cond('frequency')?.count ?? 100,
    freqWindow: cond('frequency')?.window_minutes ?? 60,
    health: !!cond('crash_free_drop'),
    threshold: cond('crash_free_drop')?.threshold ?? 99.5,
    envs: rule?.filters?.environment?.join(', ') ?? '',
    interval: (rule as (AlertRule & { frequency_minutes?: number }) | null)?.frequency_minutes ?? 30,
  });
  const [actions, setActions] = useState<Action[]>(() => (rule?.actions as Action[] | undefined)?.map((a) => ({ ...a })) ?? [{ type: 'email', to: '' }]);
  const [busy, setBusy] = useState(false);
  const set = (patch: Partial<typeof form>) => setForm((f) => ({ ...f, ...patch }));
  const setAction = (i: number, patch: Partial<Action>) => setActions((as) => as.map((a, k) => (k === i ? ({ ...a, ...patch } as Action) : a)));

  function body() {
    const conditions: AlertCondition[] = [];
    if (form.newIssue) conditions.push({ type: 'new_issue' });
    if (form.regression) conditions.push({ type: 'regression' });
    if (form.fatal) conditions.push({ type: 'fatal' });
    if (form.freq) conditions.push({ type: 'frequency', count: Number(form.freqCount), window_minutes: Number(form.freqWindow) });
    if (form.health) conditions.push({ type: 'crash_free_drop', threshold: Number(form.threshold), window_minutes: 60, min_sessions: 20 });
    const envs = form.envs.split(',').map((s) => s.trim()).filter(Boolean);
    return {
      name: form.name,
      conditions,
      filters: envs.length ? { environment: envs } : {},
      actions,
      frequency_minutes: Number(form.interval),
      enabled: (rule as (AlertRule & { enabled?: boolean }) | null)?.enabled ?? true,
    };
  }

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      if (rule) await api.put(`${p}/alert-rules/${rule.id}/`, body());
      else await api.post(`${p}/alert-rules/`, body());
      toast(rule ? 'Rule saved' : 'Rule created');
      onDone();
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err), { tone: 'error' });
    } finally {
      setBusy(false);
    }
  }

  return (
    <motion.form className="card set-card" onSubmit={submit} initial={{ opacity: 0, y: 8 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, y: 4, transition: { duration: 0.12 } }}>
      <div className="set-card-h">
        <strong>{rule ? 'Edit rule' : 'New rule'}</strong>
      </div>
      <label className="field">
        <span className="field-l">Name</span>
        <input className="input" value={form.name} onChange={(e) => set({ name: e.target.value })} required />
      </label>
      <div className="field">
        <span className="field-l">When</span>
        <div className="conds">
          <Cond checked={form.fatal} onChange={(v) => set({ fatal: v })}>The game crashes</Cond>
          <Cond checked={form.newIssue} onChange={(v) => set({ newIssue: v })}>A new issue appears</Cond>
          <Cond checked={form.regression} onChange={(v) => set({ regression: v })}>A resolved issue comes back</Cond>
          <Cond checked={form.freq} onChange={(v) => set({ freq: v })}>
            More than <input className="input num-in" type="number" min={1} value={form.freqCount} onChange={(e) => set({ freqCount: Number(e.target.value) })} /> events in{' '}
            <input className="input num-in" type="number" min={1} value={form.freqWindow} onChange={(e) => set({ freqWindow: Number(e.target.value) })} /> minutes
          </Cond>
          <Cond checked={form.health} onChange={(v) => set({ health: v })}>
            Crash-free sessions drop below <input className="input num-in" type="number" step="0.1" value={form.threshold} onChange={(e) => set({ threshold: Number(e.target.value) })} /> %
          </Cond>
        </div>
      </div>

      <div className="field">
        <span className="field-l">Send to</span>
        <div className="dests">
          <AnimatePresence initial={false}>
            {actions.map((a, i) => (
              <motion.div key={i} className="dest" initial={{ opacity: 0, height: 0 }} animate={{ opacity: 1, height: 'auto' }} exit={{ opacity: 0, height: 0 }}>
                <div className="dest-h">
                  <ChannelDot type={a.type} />
                  <strong>{CHANNELS[a.type]?.label ?? a.type}</strong>
                  {actions.length > 1 && (
                    <button type="button" className="btn xs icon ghost" aria-label="Remove destination" onClick={() => setActions((as) => as.filter((_, k) => k !== i))}>
                      <X size={13} />
                    </button>
                  )}
                </div>
                {CHANNELS[a.type]?.fields.map((f) => (
                  <label key={f.key} className="field">
                    <span className="field-l">
                      {f.label}
                      {f.optional && <span className="faint"> (optional)</span>}
                    </span>
                    {f.options ? (
                      <select className="input" value={String(a[f.key] ?? f.options[0].value)} onChange={(e) => setAction(i, { [f.key]: e.target.value })}>
                        {f.options.map((o) => (
                          <option key={o.value} value={o.value}>
                            {o.label}
                          </option>
                        ))}
                      </select>
                    ) : (
                      <input
                        className={`input ${f.mono ? 'mono' : ''}`}
                        value={Array.isArray(a[f.key]) ? (a[f.key] as string[]).join(', ') : String(a[f.key] ?? '')}
                        placeholder={f.placeholder}
                        onChange={(e) => setAction(i, { [f.key]: e.target.value })}
                        required={!f.optional}
                        spellCheck={false}
                      />
                    )}
                  </label>
                ))}
                {a.type === 'webhook' && <Headers value={a.headers ?? {}} onChange={(h) => setAction(i, { headers: h })} />}
                <p className="field-hint">{CHANNELS[a.type]?.help}</p>
              </motion.div>
            ))}
          </AnimatePresence>
          <Menu
            align="start"
            width={220}
            trigger={
              <button type="button" className="btn sm dest-add">
                <Plus size={13} /> Add destination
              </button>
            }
          >
            {Object.entries(CHANNELS).map(([k, c]) => (
              <MenuItem key={k} icon={<ChannelDot type={k} />} onSelect={() => setActions((as) => [...as, { type: k }])}>
                {c.label}
              </MenuItem>
            ))}
          </Menu>
        </div>
      </div>

      <div className="grid2">
        <label className="field">
          <span className="field-l">Only these environments</span>
          <input className="input" value={form.envs} onChange={(e) => set({ envs: e.target.value })} placeholder="demo, production" />
          <span className="field-hint">Comma separated; empty means all.</span>
        </label>
        <label className="field">
          <span className="field-l">At most once per issue every</span>
          <span className="suffix">
            <input className="input num-in" type="number" min={1} max={10080} value={form.interval} onChange={(e) => set({ interval: Number(e.target.value) })} /> minutes
          </span>
        </label>
      </div>
      <div className="set-actions">
        <button className="btn primary" disabled={busy}>
          {rule ? 'Save rule' : 'Create rule'}
        </button>
        <button type="button" className="btn ghost" onClick={onDone}>
          Cancel
        </button>
      </div>
    </motion.form>
  );
}

function Headers({ value, onChange }: { value: Record<string, string>; onChange: (h: Record<string, string>) => void }) {
  // Rows live here so a half-typed (empty or duplicate) name does not collapse into another row.
  const [rows, setRows] = useState<[string, string][]>(() => Object.entries(value));
  const update = (list: [string, string][]) => {
    setRows(list);
    onChange(Object.fromEntries(list.filter(([k]) => k.trim() !== '').map(([k, v]) => [k.trim(), v])));
  };
  return (
    <div className="field">
      <span className="field-l">
        Extra headers <span className="faint">(optional, e.g. an auth token for your server)</span>
      </span>
      {rows.map(([k, v], i) => (
        <div key={i} className="hdr-row">
          <input className="input mono" placeholder="X-Api-Key" value={k} onChange={(e) => update(rows.map((r, j) => (j === i ? [e.target.value, r[1]] : r)))} />
          <input className="input mono" placeholder="value" value={v} onChange={(e) => update(rows.map((r, j) => (j === i ? [r[0], e.target.value] : r)))} />
          <button type="button" className="btn sm icon ghost" aria-label="Remove header" onClick={() => update(rows.filter((_, j) => j !== i))}>
            <X size={13} />
          </button>
        </div>
      ))}
      <div>
        <button type="button" className="btn xs" onClick={() => update([...rows, ['', '']])}>
          <Plus size={12} /> Header
        </button>
      </div>
    </div>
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
