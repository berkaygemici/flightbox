import { useQuery } from '@tanstack/react-query';
import { ArrowUpRight, Flame, MessageSquareQuote, Rocket, Sparkles, TrendingUp, Undo2, Users, Zap } from 'lucide-react';
import { motion } from 'motion/react';
import { useEffect, useRef, type ReactNode } from 'react';
import { api, type Feedback, type Issue, type Overview as OverviewData } from '../lib/api';
import { ago, compact, percent, shortCulprit, shortType, splitTitle } from '../lib/format';
import { useNow } from '../lib/hooks';
import { signalLive, useProject } from '../lib/project';
import { Link, setQuery, useLocation } from '../lib/router';
import { TimeChart } from '../components/charts';
import { Empty, LevelMark, Meter, Picker, Skeleton, Ticker, healthTone } from '../components/ui';
import { EnvPicker, PERIODS } from './Issues';

const sum = (pts: [number, number][] | undefined) => (pts ?? []).reduce((a, p) => a + p[1], 0);

export function Overview() {
  const { api: apiBase, base, project } = useProject();
  const { query } = useLocation();
  const env = query.get('environment') ?? '';
  const period = query.get('statsPeriod') ?? '14d';
  const envQ = env ? `&environment=${encodeURIComponent(env)}` : '';
  const filters = `${env ? `&environment=${encodeURIComponent(env)}` : ''}${period !== '14d' ? `&statsPeriod=${period}` : ''}`;

  const ov = useQuery({
    queryKey: ['overview', apiBase, period, env],
    queryFn: () => api.get<OverviewData>(`${apiBase}/overview/?statsPeriod=${period}${envQ}`),
    refetchInterval: 20_000,
  });
  const top = useQuery({
    queryKey: ['issues', apiBase, 'overview-top', period, env],
    queryFn: () => api.get<Issue[]>(`${apiBase}/issues/?query=is:unresolved&sort=freq&limit=6&statsPeriod=${period}&groupStatsPeriod=${period === '24h' ? '24h' : '14d'}${envQ}`),
    refetchInterval: 30_000,
  });
  const crashes = useQuery({
    queryKey: ['issues', apiBase, 'overview-crashes', period, env],
    queryFn: () => api.get<Issue[]>(`${apiBase}/issues/?query=${encodeURIComponent('is:unresolved is:crash')}&sort=date&limit=5&statsPeriod=${period}${envQ}`),
    refetchInterval: 30_000,
  });
  const feedback = useQuery({ queryKey: ['feedback', apiBase], queryFn: () => api.get<Feedback[]>(`${apiBase}/user-feedback/`), staleTime: 60_000 });

  // Ping the logo when a refresh brings new events.
  const total = sum(ov.data?.events);
  const prev = useRef<number | null>(null);
  useEffect(() => {
    if (!ov.data) return;
    if (prev.current !== null && total > prev.current) signalLive();
    prev.current = total;
  }, [ov.data, total]);

  const d = ov.data;
  const bucket = period === '24h' ? 3600 : 86400;
  const latest = d?.releases.find((r) => r.health.sessions > 0) ?? d?.releases[0];
  const periodLabel = PERIODS.find((p) => p.value === period)?.label.toLowerCase() ?? period;

  return (
    <div className="page overview">
      <header className="page-head">
        <div>
          <h1 className="page-title">{project.name}</h1>
          <p className="page-sub">What your players ran into, {periodLabel}.</p>
        </div>
        <div className="page-actions">
          <EnvPicker value={env} apiBase={apiBase} />
          <Picker label="Time range" value={period} options={PERIODS} onChange={(v) => setQuery({ statsPeriod: v === '14d' ? null : v })} />
        </div>
      </header>

      {d && total === 0 && d.unresolvedIssues === 0 && d.releases.length === 0 && (
        <Link className="ov-start card" href={`${base}/get-started`}>
          <span className="ov-start-t">
            <strong>No events yet</strong>
            <span className="faint">Connect the game: install the Sentry Unity SDK, paste the DSN, and the first crash shows up here.</span>
          </span>
          <span className="btn primary sm">
            Set up the game <ArrowUpRight size={14} />
          </span>
        </Link>
      )}

      <div className="kpis">
        <Kpi label="Events" icon={<Zap size={14} />} value={d ? sum(d.events) : null} href={`${base}/issues?tab=all${filters}`} spark={d?.events} />
        <Kpi label="Crashes" icon={<Flame size={14} />} tone={d && sum(d.crashes) > 0 ? 'crash' : undefined} value={d ? sum(d.crashes) : null} href={`${base}/issues?tab=crashes${filters}`} spark={d?.crashes} sparkTone="crash" />
        <Kpi label="New issues" icon={<Sparkles size={14} />} tone={d && d.newIssues > 0 ? 'new' : undefined} value={d?.newIssues ?? null} href={`${base}/issues?tab=new${filters}`} />
        <Kpi label="Regressions" icon={<Undo2 size={14} />} tone={d && d.regressions > 0 ? 'regressed' : undefined} value={d?.regressions ?? null} href={`${base}/issues?tab=regressed${filters}`} />
        <Kpi label="Players affected" icon={<Users size={14} />} value={d?.usersAffected ?? null} href={`${base}/issues${filters ? `?${filters.slice(1)}` : ''}`} />
      </div>

      <div className="ov-grid">
        <section className="card ov-chart">
          <div className="card-head">
            <h2>Events and crashes</h2>
            <span className="legend">
              <span>
                <span className="sw" style={{ background: 'var(--bar)' }} /> Events
              </span>
              <span>
                <span className="sw" style={{ background: 'var(--crash)' }} /> Crashes
              </span>
            </span>
          </div>
          {d ? (
            <TimeChart
              height={220}
              bucket={bucket}
              series={[
                { key: 'events', label: 'Events', color: 'var(--bar)', points: d.events },
                { key: 'crashes', label: 'Crashes', color: 'var(--crash)', points: d.crashes },
              ]}
            />
          ) : (
            <Skeleton h={220} r={10} />
          )}
        </section>

        <section className="card ov-health">
          <div className="card-head">
            <h2>Release health</h2>
            <Link className="card-link" href={`${base}/releases`}>
              All releases <ArrowUpRight size={13} />
            </Link>
          </div>
          {!d ? (
            <Skeleton h={180} r={10} />
          ) : !latest ? (
            <Empty title="No sessions yet" icon={<Rocket size={18} />}>
              Crash-free rates appear once the SDK sends release health sessions.
            </Empty>
          ) : (
            <>
              <Link className="health-hero" href={`${base}/releases/${encodeURIComponent(latest.version)}`}>
                <span className="eyebrow">Latest release</span>
                <span className="mono health-ver">{latest.version.split('@').pop()}</span>
                <span className={`health-big health-${healthTone(latest.health.crash_free_sessions)}`}>{percent(latest.health.crash_free_sessions)}</span>
                <span className="faint">crash-free sessions</span>
                <Meter value={latest.health.crash_free_sessions} width={260} />
                <span className="health-row">
                  <span>
                    <b className={`health-${healthTone(latest.health.crash_free_users)}`}>{percent(latest.health.crash_free_users)}</b> crash-free players
                  </span>
                  <span>
                    <b>{compact(latest.health.sessions)}</b> sessions
                  </span>
                </span>
              </Link>
              {d.releases.length > 1 && (
                <ul className="health-list">
                  {d.releases
                    .filter((r) => r !== latest)
                    .slice(0, 3)
                    .map((r) => (
                      <li key={r.version}>
                        <Link href={`${base}/releases/${encodeURIComponent(r.version)}`}>
                          <span className="mono">{r.version.split('@').pop()}</span>
                          <Meter value={r.health.crash_free_sessions} width={80} />
                          <span className={`num health-${healthTone(r.health.crash_free_sessions)}`}>{percent(r.health.crash_free_sessions, 1)}</span>
                        </Link>
                      </li>
                    ))}
                </ul>
              )}
            </>
          )}
        </section>
      </div>

      <div className="ov-grid two">
        <IssueCard
          title="Most frequent"
          icon={<TrendingUp size={14} />}
          issues={top.data}
          loading={top.isLoading}
          href={`${base}/issues?sort=freq${filters}`}
          empty="No unresolved issues in this range."
        />
        <IssueCard
          title="Latest crashes"
          icon={<Flame size={14} />}
          issues={crashes.data}
          loading={crashes.isLoading}
          href={`${base}/issues?tab=crashes${filters}`}
          empty="No crashes in this range. The game held up."
          crash
        />
      </div>

      {feedback.data && feedback.data.length > 0 && (
        <section className="card ov-feedback">
          <div className="card-head">
            <h2>
              <MessageSquareQuote size={14} /> What players said
            </h2>
            <Link className="card-link" href={`${base}/feedback`}>
              All feedback <ArrowUpRight size={13} />
            </Link>
          </div>
          <div className="ov-quotes">
            {feedback.data.slice(0, 3).map((f, i) => (
              <motion.div key={f.id} className="ov-quote" initial={{ opacity: 0, y: 6 }} animate={{ opacity: 1, y: 0 }} transition={{ delay: i * 0.05 }}>
                <p>“{f.comments}”</p>
                <span className="faint">
                  {f.name ?? 'Anonymous'} · {ago(f.dateCreated)}
                  {f.issue && (
                    <>
                      {' · '}
                      <Link className="link" href={`${base}/issues/${f.issue.id}${f.eventID ? `?event=${f.eventID}` : ''}`}>
                        {f.issue.shortId}
                      </Link>
                    </>
                  )}
                </span>
              </motion.div>
            ))}
          </div>
        </section>
      )}
    </div>
  );
}

function Kpi({
  label,
  value,
  icon,
  href,
  tone,
  spark,
  sparkTone,
}: {
  label: string;
  value: number | null;
  icon: ReactNode;
  href: string;
  tone?: 'crash' | 'new' | 'regressed';
  spark?: [number, number][];
  sparkTone?: 'crash';
}) {
  const max = Math.max(1, ...(spark ?? []).map((p) => p[1]));
  return (
    <Link href={href} className={`kpi card ${tone ? `kpi-${tone}` : ''}`}>
      <span className="kpi-label">
        <span className="kpi-ic">{icon}</span>
        {label}
        <ArrowUpRight size={13} className="kpi-go" />
      </span>
      <span className="kpi-value">{value === null ? <Skeleton w={60} h={26} /> : <Ticker value={value} />}</span>
      {spark && (
        <span className="kpi-spark" aria-hidden="true">
          {spark.map(([t, v]) => (
            <span key={t} className={sparkTone === 'crash' ? 'crash' : ''} style={{ height: `${v === 0 ? 0 : Math.max(8, (v / max) * 100)}%` }} />
          ))}
        </span>
      )}
    </Link>
  );
}

function IssueCard({ title, icon, issues, loading, href, empty, crash }: { title: string; icon: ReactNode; issues?: Issue[]; loading: boolean; href: string; empty: string; crash?: boolean }) {
  const { base } = useProject();
  const now = useNow();
  return (
    <section className="card ov-issues">
      <div className="card-head">
        <h2>
          {icon} {title}
        </h2>
        <Link className="card-link" href={href}>
          View all <ArrowUpRight size={13} />
        </Link>
      </div>
      {loading ? (
        <div style={{ display: 'grid', gap: 10, padding: '4px 0' }}>
          {Array.from({ length: 4 }, (_, i) => (
            <Skeleton key={i} h={30} />
          ))}
        </div>
      ) : !issues?.length ? (
        <p className="ov-empty faint">{empty}</p>
      ) : (
        <ul className="mini-issues">
          {issues.map((i) => {
            const t = splitTitle(i.title, i.metadata?.type);
            return (
              <li key={i.id}>
                <Link href={`${base}/issues/${i.id}`} className="mini-issue">
                  <LevelMark level={i.level} crash={i.isCrash} />
                  <span className="mini-t">
                    <span className="mini-title">
                      <b>{t.type ? shortType(t.type) : t.value}</b>
                      {t.type && t.value && <span className="faint"> {t.value}</span>}
                    </span>
                    <span className="mini-sub mono faint">{i.culprit ? shortCulprit(i.culprit) : i.shortId}</span>
                  </span>
                  <span className="mini-n">
                    <b className="num">{compact(i.count)}</b>
                    <span className="faint">{crash ? ago(i.lastSeen, now) : `${compact(i.userCount)} players`}</span>
                  </span>
                </Link>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
