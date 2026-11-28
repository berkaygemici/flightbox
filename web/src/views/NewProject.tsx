// Add a game: name, engine, and how loud to be about its crashes, as Sentry's "Create project"
// asks (platform, project name, alert frequency).

import { useQueryClient } from '@tanstack/react-query';
import { ArrowLeft, ArrowRight, Bell, BellOff, Box, Code2 } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { type FormEvent, type ReactNode, useState } from 'react';
import { api, type Project } from '../lib/api';
import { Link, navigate } from '../lib/router';
import { useMe } from '../lib/session';
import { Mark } from '../components/Logo';
import { toast } from '../components/Toasts';
import { CHANNELS, ChannelDot } from './AlertsSettings';

export type Engine = 'unity' | 'other';

/** The slug the server will make (src/api/projects.rs `slugify`), for a live preview. */
export function slugPreview(s: string): string {
  const fold: Record<string, string> = { ş: 's', ğ: 'g', ı: 'i', İ: 'i', ç: 'c', ö: 'o', ü: 'u', ø: 'o', ß: 's', ñ: 'n' };
  const ascii = [...s.trim()]
    .map((c) => fold[c] ?? fold[c.toLowerCase()] ?? c)
    .join('')
    .normalize('NFD')
    .replace(/[̀-ͯ]/g, '')
    .toLowerCase();
  return ascii.replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 50);
}

export function EngineChoice({ value, onChange }: { value: Engine; onChange: (v: Engine) => void }) {
  const options: { key: Engine; title: string; body: string; icon: ReactNode }[] = [
    { key: 'unity', title: 'Unity', body: 'Sentry Unity SDK: C# exceptions with line numbers, native crashes, app hangs, release health.', icon: <Box size={18} /> },
    { key: 'other', title: 'Another engine', body: 'Any Sentry SDK (Unreal, Godot, .NET, native). Point its DSN here.', icon: <Code2 size={18} /> },
  ];
  return (
    <div className="field">
      <span>Engine</span>
      <div className="choice-grid">
        {options.map((o) => (
          <button type="button" key={o.key} className={`choice ${value === o.key ? 'on' : ''}`} onClick={() => onChange(o.key)} aria-pressed={value === o.key}>
            <span className="choice-ic">{o.icon}</span>
            <span className="choice-t">{o.title}</span>
            <span className="choice-b">{o.body}</span>
            {value === o.key && <motion.span layoutId="choice-ring" className="choice-ring" transition={{ type: 'spring', stiffness: 500, damping: 38 }} />}
          </button>
        ))}
      </div>
    </div>
  );
}

export function NewProject() {
  const me = useMe();
  const qc = useQueryClient();
  const orgs = [...new Set(me.projects.map((p) => p.organization.slug))];
  const [f, setF] = useState({ name: '', engine: 'unity' as Engine, org: orgs[0] ?? '', alerts: 'crashes' as 'crashes' | 'later', channel: 'discord', url: '' });
  const [busy, setBusy] = useState(false);
  const set = (patch: Partial<typeof f>) => setF((x) => ({ ...x, ...patch }));
  const back = me.projects[0] ? `/${me.projects[0].organization.slug}/${me.projects[0].slug}` : '/';

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    try {
      const p = await api.post<Project>(`/organizations/${f.org}/projects/`, { name: f.name, platform: f.engine === 'unity' ? 'unity' : 'other' });
      if (f.alerts === 'crashes' && f.url.trim()) {
        const action = f.channel === 'webhook' ? { type: 'webhook', url: f.url.trim() } : { type: f.channel, webhook_url: f.url.trim() };
        try {
          await api.post(`/projects/${f.org}/${p.slug}/alert-rules/`, {
            name: 'Crashes, new issues and regressions',
            conditions: [{ type: 'fatal' }, { type: 'new_issue' }, { type: 'regression' }],
            actions: [action],
          });
        } catch (err) {
          toast(`The game was created, but the alert was not: ${err instanceof Error ? err.message : err}`, { tone: 'error', ms: 7000 });
        }
      }
      await qc.invalidateQueries({ queryKey: ['session'] });
      navigate(`/${f.org}/${p.slug}/get-started`);
    } catch (err) {
      toast(err instanceof Error ? err.message : String(err), { tone: 'error' });
    } finally {
      setBusy(false);
    }
  }

  const needsOrg = orgs.length === 0;

  return (
    <div className="newp">
      <header className="newp-top">
        <Link href={back} className="crumbs-back">
          <ArrowLeft size={14} /> Back
        </Link>
        <Mark size={26} />
        <span />
      </header>
      <motion.form className="newp-card" onSubmit={submit} initial={{ opacity: 0, y: 10 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: 0.4, ease: [0.22, 1, 0.36, 1] }}>
        <h1>Add a game</h1>
        <p className="faint">Each game gets its own DSN, issues, releases and alerts.</p>

        {needsOrg ? (
          <p className="login-err">Your account is in no studio yet. Ask an admin to add you.</p>
        ) : (
          <>
            <label className="field">
              <span>Game name</span>
              <input className="input" required autoFocus value={f.name} onChange={(e) => set({ name: e.target.value })} placeholder="My Game" />
              {f.name && (
                <span className="field-hint">
                  Issue ids will look like <code>{slugPreview(f.name).toUpperCase()}-1</code>
                </span>
              )}
            </label>
            {orgs.length > 1 && (
              <label className="field">
                <span>Studio</span>
                <select className="input" value={f.org} onChange={(e) => set({ org: e.target.value })}>
                  {orgs.map((o) => (
                    <option key={o}>{o}</option>
                  ))}
                </select>
              </label>
            )}
            <EngineChoice value={f.engine} onChange={(v) => set({ engine: v })} />

            <div className="field">
              <span>Alerts</span>
              <div className="choice-grid">
                <button type="button" className={`choice ${f.alerts === 'crashes' ? 'on' : ''}`} onClick={() => set({ alerts: 'crashes' })}>
                  <span className="choice-ic">
                    <Bell size={18} />
                  </span>
                  <span className="choice-t">Crashes, new issues and regressions</span>
                  <span className="choice-b">A message when the game crashes, a new error appears, or a fixed one comes back.</span>
                  {f.alerts === 'crashes' && <motion.span layoutId="alert-ring" className="choice-ring" />}
                </button>
                <button type="button" className={`choice ${f.alerts === 'later' ? 'on' : ''}`} onClick={() => set({ alerts: 'later' })}>
                  <span className="choice-ic">
                    <BellOff size={18} />
                  </span>
                  <span className="choice-t">I'll set up alerts later</span>
                  <span className="choice-b">Settings → Alerts has every channel and condition.</span>
                  {f.alerts === 'later' && <motion.span layoutId="alert-ring" className="choice-ring" />}
                </button>
              </div>
            </div>
            <AnimatePresence initial={false}>
              {f.alerts === 'crashes' && (
                <motion.div className="field" initial={{ opacity: 0, height: 0 }} animate={{ opacity: 1, height: 'auto' }} exit={{ opacity: 0, height: 0 }} style={{ overflow: 'hidden' }}>
                  <span>Send them to</span>
                  <div className="chan-row">
                    {['discord', 'slack', 'msteams', 'googlechat', 'mattermost', 'webhook'].map((c) => (
                      <button type="button" key={c} className={`chan ${f.channel === c ? 'on' : ''}`} onClick={() => set({ channel: c })}>
                        <ChannelDot type={c} /> {CHANNELS[c].label}
                      </button>
                    ))}
                  </div>
                  <input
                    className="input mono"
                    value={f.url}
                    onChange={(e) => set({ url: e.target.value })}
                    placeholder={CHANNELS[f.channel].fields[0].placeholder}
                    spellCheck={false}
                  />
                  <span className="field-hint">
                    {CHANNELS[f.channel].help} Leave it empty to add it later. Telegram and more options are in Settings → Alerts.
                  </span>
                </motion.div>
              )}
            </AnimatePresence>
            <div className="setup-actions">
              <span />
              <button className="btn primary" disabled={busy || !f.name.trim()}>
                {busy ? 'Creating…' : (
                  <>
                    Create and set up <ArrowRight size={15} />
                  </>
                )}
              </button>
            </div>
          </>
        )}
      </motion.form>
    </div>
  );
}
