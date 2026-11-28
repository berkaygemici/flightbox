import { ArrowRight } from 'lucide-react';
import { motion } from 'motion/react';
import { useQuery } from '@tanstack/react-query';
import { type FormEvent, useState } from 'react';
import { api, ApiError } from '../lib/api';
import { navigate, useLocation } from '../lib/router';
import { useSessionActions } from '../lib/session';
import { Mark } from '../components/Logo';

export function Login() {
  const { query } = useLocation();
  const { login } = useSessionActions();
  const [email, setEmail] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [shake, setShake] = useState(0);
  const setup = useQuery({ queryKey: ['setup-status'], queryFn: () => api.get<{ needed: boolean }>('/setup/'), staleTime: 30_000 });

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await login(email, password);
      const next = query.get('next');
      navigate(next && next.startsWith('/') && !next.startsWith('//') && !next.startsWith('/login') ? next : '/', { replace: true });
    } catch (err) {
      setError(err instanceof ApiError && err.status === 401 ? 'That email and password do not match.' : String(err instanceof Error ? err.message : err));
      setShake((s) => s + 1);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="login">
      <svg className="login-trace" viewBox="0 0 1440 900" preserveAspectRatio="xMidYMid slice" aria-hidden="true">
        <defs>
          <linearGradient id="lt" x1="0" x2="1">
            <stop offset="0" stopColor="#18181b" stopOpacity="0" />
            <stop offset=".7" stopColor="#18181b" stopOpacity=".14" />
            <stop offset="1" stopColor="#18181b" stopOpacity=".22" />
          </linearGradient>
        </defs>
        <motion.path
          d="M-40 760 C 260 760, 420 700, 560 560 S 820 300, 1010 300 S 1240 330, 1290 250"
          fill="none"
          stroke="url(#lt)"
          strokeWidth="2"
          strokeLinecap="round"
          initial={{ pathLength: 0 }}
          animate={{ pathLength: 1 }}
          transition={{ duration: 1.8, ease: [0.65, 0, 0.35, 1] }}
        />
        <motion.circle
          cx="1300"
          cy="234"
          r="9"
          fill="none"
          stroke="#ff5b1f"
          strokeWidth="3"
          initial={{ scale: 0, opacity: 0 }}
          animate={{ scale: 1, opacity: 1 }}
          transition={{ delay: 1.75, type: 'spring', stiffness: 380, damping: 14 }}
          style={{ transformOrigin: '1300px 234px' }}
        />
      </svg>

      <motion.div
        className="login-card"
        initial={{ opacity: 0, y: 12 }}
        animate={{ opacity: 1, y: 0 }}
        transition={{ duration: 0.5, ease: [0.22, 1, 0.36, 1], delay: 0.1 }}
      >
        <Mark size={44} animate />
        <h1>Sign in to flightbox</h1>
        <p className="faint">Crashes and errors from your Unity game.</p>
        {setup.data?.needed && (
          <div className="setup-note">
            <p>
              <b>This server has no account yet.</b> Open the setup link it printed when it started (<code>/setup?token=…</code>), e.g. with{' '}
              <code>docker compose logs flightbox | grep setup</code>.
            </p>
          </div>
        )}
        <motion.form
          key={shake}
          onSubmit={submit}
          animate={shake ? { x: [0, -8, 7, -5, 3, 0] } : undefined}
          transition={{ duration: 0.4 }}
        >
          <label className="field">
            <span>Email</span>
            <input className="input" type="email" autoComplete="username" value={email} onChange={(e) => setEmail(e.target.value)} required autoFocus />
          </label>
          <label className="field">
            <span>Password</span>
            <input className="input" type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} required />
          </label>
          {error && (
            <motion.p className="login-err" initial={{ opacity: 0, y: -4 }} animate={{ opacity: 1, y: 0 }} role="alert">
              {error}
            </motion.p>
          )}
          <button className="btn primary login-btn" disabled={busy}>
            {busy ? <span className="spinner light" /> : <>Continue <ArrowRight size={15} /></>}
          </button>
        </motion.form>
      </motion.div>
    </div>
  );
}
