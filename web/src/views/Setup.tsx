// First run: the first account, the studio and the first game, in three short steps.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { ArrowLeft, ArrowRight, Check } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { type FormEvent, type ReactNode, useState } from 'react';
import { api } from '../lib/api';
import { navigate, useLocation } from '../lib/router';
import { Mark } from '../components/Logo';
import { EngineChoice, type Engine, slugPreview } from './NewProject';

const STEPS = ['Your account', 'Your studio', 'Your game'];

export function Setup() {
  const { query } = useLocation();
  const token = query.get('token') ?? '';
  const qc = useQueryClient();
  const status = useQuery({ queryKey: ['setup-status'], queryFn: () => api.get<{ needed: boolean }>('/setup/') });
  const [step, setStep] = useState(0);
  const [dir, setDir] = useState(1);
  const [f, setF] = useState({ name: '', email: '', password: '', organization: '', project: '', engine: 'unity' as Engine });
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const set = (patch: Partial<typeof f>) => setF((x) => ({ ...x, ...patch }));

  if (status.data && !status.data.needed) {
    queueMicrotask(() => navigate('/login', { replace: true }));
    return null;
  }

  const go = (n: number) => {
    setDir(n > step ? 1 : -1);
    setError(null);
    setStep(n);
  };

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (step < 2) return go(step + 1);
    setBusy(true);
    setError(null);
    try {
      const r = await api.post<{ organization: { slug: string }; project: { slug: string } }>('/setup/', {
        token,
        name: f.name,
        email: f.email,
        password: f.password,
        organization: f.organization,
        project: f.project,
        platform: f.engine === 'unity' ? 'unity' : 'other',
      });
      await qc.invalidateQueries({ queryKey: ['session'] });
      navigate(`/${r.organization.slug}/${r.project.slug}/get-started`, { replace: true });
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
      // A problem with the account fields sends the user back to them.
      if (/password|email/i.test(String(err))) go(0);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="login">
      <motion.div className="login-card setup-card" initial={{ opacity: 0, y: 12 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: 0.5, ease: [0.22, 1, 0.36, 1] }}>
        <Mark size={40} animate />
        <h1>Welcome to flightbox</h1>
        <p className="faint">Three steps and your game can send its first crash.</p>

        {!token ? (
          <div className="setup-note">
            <p>
              Setup needs the one-time link the server printed when it started. It looks like <code>/setup?token=…</code>.
            </p>
            <pre className="code">docker compose logs flightbox | grep setup</pre>
            <p className="faint small">
              Or create the first account on the server: <code>flightbox init --org &lt;studio&gt; --project &lt;game&gt; --email &lt;you&gt;</code>
            </p>
          </div>
        ) : (
          <>
            <ol className="steps">
              {STEPS.map((s, i) => (
                <li key={s} className={i === step ? 'on' : i < step ? 'done' : ''}>
                  <span className="steps-n">{i < step ? <Check size={11} strokeWidth={3} /> : i + 1}</span>
                  {s}
                </li>
              ))}
            </ol>
            <form onSubmit={submit}>
              <div className="step-frame">
                <AnimatePresence mode="wait" initial={false} custom={dir}>
                  <motion.div
                    key={step}
                    custom={dir}
                    initial={{ opacity: 0, x: dir * 24 }}
                    animate={{ opacity: 1, x: 0 }}
                    exit={{ opacity: 0, x: dir * -24 }}
                    transition={{ duration: 0.22, ease: [0.22, 1, 0.36, 1] }}
                    className="step-body"
                  >
                    {step === 0 && (
                      <>
                        <Field label="Your name">
                          <input className="input" value={f.name} onChange={(e) => set({ name: e.target.value })} autoFocus autoComplete="name" />
                        </Field>
                        <Field label="Email">
                          <input className="input" type="email" required value={f.email} onChange={(e) => set({ email: e.target.value })} autoComplete="username" />
                        </Field>
                        <Field label="Password" hint="At least 10 characters.">
                          <input className="input" type="password" required minLength={10} value={f.password} onChange={(e) => set({ password: e.target.value })} autoComplete="new-password" />
                        </Field>
                      </>
                    )}
                    {step === 1 && (
                      <Field label="Studio name" hint={f.organization ? <>Address: <code>/{slugPreview(f.organization)}</code></> : 'Your team or company. You can add more games later.'}>
                        <input className="input" required value={f.organization} onChange={(e) => set({ organization: e.target.value })} placeholder="Acme Games" autoFocus />
                      </Field>
                    )}
                    {step === 2 && (
                      <>
                        <Field label="Game name" hint={f.project ? <>Used in issue ids like <code>{slugPreview(f.project).toUpperCase()}-1</code></> : undefined}>
                          <input className="input" required value={f.project} onChange={(e) => set({ project: e.target.value })} placeholder="My Game" autoFocus />
                        </Field>
                        <EngineChoice value={f.engine} onChange={(v) => set({ engine: v })} />
                      </>
                    )}
                  </motion.div>
                </AnimatePresence>
              </div>
              {error && (
                <motion.p className="login-err" initial={{ opacity: 0, y: -4 }} animate={{ opacity: 1, y: 0 }} role="alert">
                  {error}
                </motion.p>
              )}
              <div className="setup-actions">
                {step > 0 ? (
                  <button type="button" className="btn ghost" onClick={() => go(step - 1)}>
                    <ArrowLeft size={15} /> Back
                  </button>
                ) : (
                  <span />
                )}
                <button className="btn primary" disabled={busy}>
                  {step < 2 ? (
                    <>
                      Continue <ArrowRight size={15} />
                    </>
                  ) : busy ? (
                    'Creating…'
                  ) : (
                    <>
                      Create and set up the game <ArrowRight size={15} />
                    </>
                  )}
                </button>
              </div>
            </form>
          </>
        )}
      </motion.div>
    </div>
  );
}

function Field({ label, hint, children }: { label: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <label className="field">
      <span>{label}</span>
      {children}
      {hint && <span className="field-hint">{hint}</span>}
    </label>
  );
}
