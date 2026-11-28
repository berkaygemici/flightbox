// Setting up a game: install the SDK, point it here, choose what to collect, upload symbols,
// and watch the first event arrive. Unity names and defaults follow Sentry Unity 4.8
// (src/Sentry.Unity/SentryUnityOptions.cs, SentryCliOptions.cs, Editor/ConfigurationWindow/*).

import { useQuery } from '@tanstack/react-query';
import { ArrowRight, Bell, Bot, Check as CheckIcon, Copy, ExternalLink, KeyRound, Shield, Sparkles } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { type ReactNode, useMemo, useState } from 'react';
import { api, type ClientKey, type EventSummary } from '../lib/api';
import { useCopy } from '../lib/hooks';
import { useProject } from '../lib/project';
import { Link } from '../lib/router';
import { useMe } from '../lib/session';
import { Mark } from '../components/Logo';
import { toast } from '../components/Toasts';
import { Check, Tip } from '../components/ui';
import { type Choices, DEFAULTS, optionsScript } from '../lib/unityOptions';

const SDK_VERSION = '4.8.0';

function CopyBlock({ code, label }: { code: string; label?: string }) {
  const [copied, copy] = useCopy();
  return (
    <div className="code-wrap">
      {label && <div className="code-label">{label}</div>}
      <pre className="code">{code}</pre>
      <button type="button" className="btn sm code-copy" onClick={() => copy(code)}>
        {copied === code ? <CheckIcon size={13} /> : <Copy size={13} />} {copied === code ? 'Copied' : 'Copy'}
      </button>
    </div>
  );
}

function CopyValue({ label, value }: { label: string; value: string }) {
  const [copied, copy] = useCopy();
  return (
    <div className="kv">
      <span className="kv-k">{label}</span>
      <code className="kv-v">{value}</code>
      <button type="button" className="btn xs" onClick={() => copy(value)}>
        {copied === value ? <CheckIcon size={12} /> : <Copy size={12} />} {copied === value ? 'Copied' : 'Copy'}
      </button>
    </div>
  );
}

function Step({ n, title, children, done }: { n: number; title: string; children: ReactNode; done?: boolean }) {
  return (
    <section className={`gs-step ${done ? 'done' : ''}`}>
      <div className="gs-rail">
        <span className="gs-n">{done ? <CheckIcon size={13} strokeWidth={3} /> : n}</span>
      </div>
      <div className="gs-body">
        <h2>{title}</h2>
        {children}
      </div>
    </section>
  );
}

const Path = ({ children }: { children: ReactNode }) => <span className="path">{children}</span>;

// ---- What to collect ------------------------------------------------------------------------------

function Toggle({ checked, onChange, title, hint }: { checked: boolean; onChange: (v: boolean) => void; title: ReactNode; hint?: ReactNode }) {
  return (
    <div className={`opt ${checked ? 'on' : ''}`} onClick={(e) => (e.target as HTMLElement).tagName !== 'INPUT' && onChange(!checked)}>
      <Check checked={checked} onChange={onChange} />
      <span className="opt-t">
        <span>{title}</span>
        {hint && <span className="opt-h">{hint}</span>}
      </span>
    </div>
  );
}

function Configure({ c, set }: { c: Choices; set: (p: Partial<Choices>) => void }) {
  return (
    <div className="cfg">
      <div className="cfg-form">
        <div className="cfg-group">
          <div className="eyebrow">Environment</div>
          <div className="env-row">
            <input className="input" value={c.environment} onChange={(e) => set({ environment: e.target.value })} />
            {['production', 'demo', 'playtest'].map((e) => (
              <button type="button" key={e} className={`chip-btn ${c.environment === e ? 'on' : ''}`} onClick={() => set({ environment: e })}>
                {e}
              </button>
            ))}
          </div>
          <Toggle checked={c.devEnvironment} onChange={(v) => set({ devEnvironment: v })} title='Development builds report as "development"' hint="Keeps your own test runs out of the players' numbers." />
          <label className="field" style={{ marginTop: 6 }}>
            <span className="field-l">
              Release <span className="faint">(optional)</span>
            </span>
            <input className="input mono" value={c.release} onChange={(e) => set({ release: e.target.value })} placeholder="empty: Unity's productName@version" />
          </label>
        </div>
        <div className="cfg-group">
          <div className="eyebrow">Native crashes</div>
          <div className="plat-row">
            {(
              [
                ['windows', 'Windows'],
                ['macos', 'macOS'],
                ['linux', 'Linux'],
                ['android', 'Android'],
                ['ios', 'iOS'],
              ] as const
            ).map(([k, label]) => (
              <button type="button" key={k} className={`chip-btn ${c[k] ? 'on' : ''}`} onClick={() => set({ [k]: !c[k] } as Partial<Choices>)} aria-pressed={c[k]}>
                {c[k] && <CheckIcon size={12} strokeWidth={3} />} {label}
              </button>
            ))}
          </div>
          <p className="opt-h">Crashes in the engine or a plugin, sent as minidumps. On macOS with the Mono scripting backend they need IL2CPP; Windows Mono builds are covered.</p>
          <Toggle checked={c.il2cppLines} onChange={(v) => set({ il2cppLines: v })} title="IL2CPP line numbers" hint="For IL2CPP builds; needs the symbol upload below." />
        </div>
        <div className="cfg-group">
          <div className="eyebrow">Freezes and health</div>
          <Toggle
            checked={c.appHangs}
            onChange={(v) => set({ appHangs: v })}
            title={
              <>
                Report the game freezing for{' '}
                <input className="input num-in" type="number" min={1} max={60} value={c.appHangSeconds} onChange={(e) => set({ appHangSeconds: Number(e.target.value) })} /> seconds
              </>
            }
          />
          <Toggle checked={c.sessions} onChange={(v) => set({ sessions: v })} title="Release health (crash-free sessions and players)" hint="Sessions cost nothing here: no quota." />
        </div>
        <div className="cfg-group">
          <div className="eyebrow">What an event carries</div>
          <Toggle checked={c.screenshots} onChange={(v) => set({ screenshots: v })} title="A screenshot" hint="Helpful, but it can show player names or chat." />
          <Toggle checked={c.hierarchy} onChange={(v) => set({ hierarchy: v })} title="The scene hierarchy" />
          <Toggle checked={c.pii} onChange={(v) => set({ pii: v })} title="Personal data (IP address, user name)" hint="Off is recommended. flightbox also scrubs IPs and user names in paths." />
        </div>
      </div>
      <div className="cfg-out">
        <CopyBlock code={optionsScript(c)} label="FlightboxSentryOptions.cs" />
        <p className="opt-h">
          In Unity: <Path>Tools → Sentry → Options Config</Path>, press <b>New</b>, name it <code>FlightboxSentryOptions</code> and replace the file with this. It runs at build time and at startup.
        </p>
      </div>
    </div>
  );
}

// ---- First event ------------------------------------------------------------------------------------

function FirstEvent({ events, base }: { events: EventSummary[] | undefined; base: string }) {
  const first = events?.[0];
  return (
    <div className={`first-ev ${first ? 'got' : ''}`}>
      <AnimatePresence mode="wait" initial={false}>
        {first ? (
          <motion.div key="got" className="first-ev-in" initial={{ opacity: 0, scale: 0.96 }} animate={{ opacity: 1, scale: 1 }} transition={{ type: 'spring', stiffness: 380, damping: 26 }}>
            <span className="first-ok">
              <CheckIcon size={18} strokeWidth={3} />
            </span>
            <div className="first-t">
              <strong>Your game is connected</strong>
              <span className="faint">{first.title}</span>
            </div>
            <Link className="btn primary sm" href={first.groupID ? `${base}/issues/${first.groupID}` : `${base}/issues`}>
              Open it <ArrowRight size={14} />
            </Link>
          </motion.div>
        ) : (
          <motion.div key="wait" className="first-ev-in" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }}>
            <span className="radar">
              <Mark size={26} />
              <span className="radar-ring" />
              <span className="radar-ring r2" />
            </span>
            <div className="first-t">
              <strong>Waiting for the first event…</strong>
              <span className="faint">This updates by itself the moment it arrives.</span>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

// ---- Page -------------------------------------------------------------------------------------------

export function GetStarted() {
  const { org, slug, base, api: apiBase, project } = useProject();
  const me = useMe();
  const unity = (project.platform ?? 'unity') === 'unity';
  const keys = useQuery({ queryKey: ['keys', apiBase], queryFn: () => api.get<ClientKey[]>(`${apiBase}/keys/`) });
  const events = useQuery({
    queryKey: ['first-event', apiBase],
    queryFn: () => api.get<EventSummary[]>(`${apiBase}/events/?limit=1`),
    refetchInterval: (q) => (q.state.data?.length ? false : 3000),
  });
  const [c, setC] = useState<Choices>(DEFAULTS);
  const set = (p: Partial<Choices>) => setC((x) => ({ ...x, ...p }));
  const [token, setToken] = useState<string | null>(null);
  const dsn = keys.data?.find((k) => k.isActive)?.dsn.public ?? '…';
  const url = location.origin;
  const connected = !!events.data?.length;

  async function createToken() {
    try {
      const t = me.user.isAdmin
        ? await api.post<{ token: string }>(`/organizations/${org}/org-auth-tokens/`, { name: `${slug} builds` })
        : await api.post<{ token: string }>('/api-tokens/', { name: `${slug} builds` });
      setToken(t.token);
      toast('Token created. It is shown only here, once.');
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    }
  }

  const releaseCmds = useMemo(
    () =>
      `export SENTRY_AUTH_TOKEN=${token ?? '<token>'}${unity ? '' : `\nexport SENTRY_URL=${url}`}
VERSION="${slug}@1.2.3"
sentry-cli releases new "$VERSION" --org ${org} --project ${slug}
sentry-cli releases set-commits "$VERSION" --auto --org ${org}
sentry-cli releases finalize "$VERSION" --org ${org} --project ${slug}`,
    [token, org, slug, unity, url],
  );

  return (
    <div className="page gs">
      <header className="gs-head">
        <div>
          <div className="eyebrow">{unity ? 'Unity' : 'Sentry SDK'} · setup</div>
          <h1 className="page-title">Connect {project.name}</h1>
          <p className="page-sub">
            {unity
              ? 'The stock Sentry Unity SDK, pointed at this server. Nothing else in the game changes.'
              : 'Any Sentry SDK works: point its DSN at this server.'}
          </p>
        </div>
        <FirstEvent events={events.data} base={base} />
      </header>

      <div className="gs-steps">
        {unity ? (
          <>
            <Step n={1} title="Install the Sentry Unity SDK">
              <p>
                <Path>Window → Package Manager → + → Add package from git URL…</Path>
              </p>
              <CopyBlock code={`https://github.com/getsentry/unity.git#${SDK_VERSION}`} />
              <p className="opt-h">{SDK_VERSION} is the version flightbox is tested with; other 4.x versions are set up the same way. Already using Sentry? Skip this.</p>
            </Step>

            <Step n={2} title="Point it at flightbox">
              <p>
                <Path>Tools → Sentry → Core → DSN</Path>
              </p>
              <CopyBlock code={dsn} />
              <p className="opt-h">Moving from sentry.io? Replacing the DSN is all it takes.</p>
            </Step>

            <Step n={3} title="Choose what to collect">
              <Configure c={c} set={set} />
            </Step>

            <Step n={4} title="Line numbers and native symbols">
              <p>
                C# line numbers come from your build's PDBs, native stacks from symbols. The SDK uploads them at build time: <Path>Tools → Sentry → Debug Symbols</Path>, turn on <b>Upload Symbols</b> and fill in:
              </p>
              <div className="kvs">
                <div className="kv">
                  <span className="kv-k">Auth Token</span>
                  {token ? (
                    <>
                      <code className="kv-v">{token}</code>
                      <CopyInline value={token} />
                    </>
                  ) : (
                    <button type="button" className="btn sm primary" onClick={() => void createToken()}>
                      <KeyRound size={13} /> Create a token
                    </button>
                  )}
                </div>
                <CopyValue label="Organization" value={org} />
                <CopyValue label="Project Name" value={slug} />
              </div>
              <p className="opt-h">
                No server URL to enter: the SDK sends uploads to the DSN's server. Engine symbols (UnityPlayer) and Windows' come from Unity's and Microsoft's symbol servers.
              </p>
            </Step>

            <Step n={5} title="Releases from your build pipeline (optional)">
              <p>So issues know which build fixed them, and regressions name the release they came back in:</p>
              <CopyBlock code={releaseCmds} />
            </Step>

            <Step n={6} title="Send a test event" done={connected}>
              <p>Press Play in the Editor (errors there are sent by default) or run a build, and call:</p>
              <CopyBlock code={'using Sentry;\n\nSentrySdk.CaptureMessage("Hello from my game");'} />
            </Step>
          </>
        ) : (
          <>
            <Step n={1} title="Install your engine's Sentry SDK">
              <div className="sdk-links">
                {[
                  ['Unreal Engine', 'https://docs.sentry.io/platforms/unreal/'],
                  ['Godot', 'https://docs.sentry.io/platforms/godot/'],
                  ['.NET', 'https://docs.sentry.io/platforms/dotnet/'],
                  ['Native (C/C++)', 'https://docs.sentry.io/platforms/native/'],
                ].map(([name, href]) => (
                  <a key={name} className="sdk-link" href={href} target="_blank" rel="noreferrer">
                    {name} <ExternalLink size={12} />
                  </a>
                ))}
              </div>
            </Step>
            <Step n={2} title="Point it at flightbox">
              <p>Use this DSN wherever the SDK's guide asks for one:</p>
              <CopyBlock code={dsn} />
            </Step>
            <Step n={3} title="Upload debug files">
              <p>With sentry-cli, pointed at this server:</p>
              <div className="kvs">
                <div className="kv">
                  <span className="kv-k">Token</span>
                  {token ? (
                    <>
                      <code className="kv-v">{token}</code>
                      <CopyInline value={token} />
                    </>
                  ) : (
                    <button type="button" className="btn sm primary" onClick={() => void createToken()}>
                      <KeyRound size={13} /> Create a token
                    </button>
                  )}
                </div>
              </div>
              <CopyBlock code={`export SENTRY_URL=${url}\nexport SENTRY_AUTH_TOKEN=${token ?? '<token>'}\nsentry-cli debug-files upload --org ${org} --project ${slug} --wait path/to/symbols`} />
            </Step>
            <Step n={4} title="Send a test event" done={connected}>
              <p>Trigger an error in the game; it shows up here as soon as it arrives.</p>
            </Step>
          </>
        )}
      </div>

      <div className="gs-next">
        <div className="eyebrow">Next</div>
        <div className="gs-cards">
          <Link className="gs-card" href={`${base}/settings/alerts`}>
            <Bell size={16} />
            <strong>Alerts</strong>
            <span className="faint">Crashes to Discord, Slack, Teams, Telegram or your server.</span>
          </Link>
          <Link className="gs-card" href={`${base}/settings/mcp`}>
            <Bot size={16} />
            <strong>AI assistants</strong>
            <span className="faint">Let Claude Code or Cursor read crashes next to your code.</span>
          </Link>
          <Link className="gs-card" href={`${base}/settings/project`}>
            <Shield size={16} />
            <strong>Data & privacy</strong>
            <span className="faint">How long events and minidumps are kept.</span>
          </Link>
          <Link className="gs-card" href={`${base}/settings/members`}>
            <Sparkles size={16} />
            <strong>Invite the team</strong>
            <span className="faint">Everyone sees the same issues.</span>
          </Link>
        </div>
      </div>
    </div>
  );
}

function CopyInline({ value }: { value: string }) {
  const [copied, copy] = useCopy();
  return (
    <Tip label="Shown only once">
      <button type="button" className="btn xs" onClick={() => copy(value)}>
        {copied === value ? <CheckIcon size={12} /> : <Copy size={12} />} {copied === value ? 'Copied' : 'Copy'}
      </button>
    </Tip>
  );
}
