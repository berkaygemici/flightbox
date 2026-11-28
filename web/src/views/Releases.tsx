import { useQuery } from '@tanstack/react-query';
import { Rocket } from 'lucide-react';
import { motion } from 'motion/react';
import { api, type Release } from '../lib/api';
import { ago, compact, percent } from '../lib/format';
import { useNow } from '../lib/hooks';
import { useProject } from '../lib/project';
import { navigate } from '../lib/router';
import { Empty, Loading, Meter, Tip, healthTone } from '../components/ui';

export function splitVersion(v: string): { pkg: string; ver: string } {
  const i = v.indexOf('@');
  return i < 0 ? { pkg: '', ver: v } : { pkg: v.slice(0, i), ver: v.slice(i + 1) };
}

export function Releases() {
  const { org, slug, base } = useProject();
  const now = useNow();
  const q = useQuery({
    queryKey: ['releases', org, slug],
    queryFn: () => api.get<Release[]>(`/projects/${org}/${slug}/releases/?statsPeriod=90d`),
    refetchInterval: 60_000,
  });

  return (
    <div className="page">
      <header className="page-head">
        <div>
          <h1 className="page-title">Releases</h1>
          <p className="page-sub">How each build holds up, from the SDK’s sessions over the last 90 days.</p>
        </div>
      </header>

      {q.isLoading ? (
        <Loading />
      ) : q.isError ? (
        <Empty title="Could not load releases">{String(q.error)}</Empty>
      ) : !q.data?.length ? (
        <Empty title="No releases yet" icon={<Rocket size={18} />}>
          A release appears with its first event, or when the build runs <code>sentry-cli releases new</code>.
        </Empty>
      ) : (
        <div className="rtable card">
          <div className="rrow rhead">
            <span>Release</span>
            <span>Crash-free sessions</span>
            <span>Crash-free players</span>
            <span>Adoption (24h)</span>
            <span className="r">Sessions</span>
            <span className="r">New issues</span>
            <span>Last deploy</span>
          </div>
          {q.data.map((r, i) => {
            const h = r.projects.find((p) => p.slug === slug)?.healthData;
            const { pkg, ver } = splitVersion(r.version);
            const newGroups = r.projects.find((p) => p.slug === slug)?.newGroups ?? r.newGroups;
            return (
              <motion.button
                key={r.version}
                className="rrow rbody"
                onClick={() => navigate(`${base}/releases/${encodeURIComponent(r.version)}`)}
                initial={{ opacity: 0, y: 4 }}
                animate={{ opacity: 1, y: 0 }}
                transition={{ delay: Math.min(0.3, i * 0.03) }}
              >
                <span className="rel">
                  <span className="rel-ver mono">{ver}</span>
                  <span className="faint rel-sub">
                    {pkg && <span className="mono">{pkg} · </span>}
                    {ago(r.dateCreated, now)}
                    {r.commitCount > 0 && <> · {r.commitCount} commits</>}
                  </span>
                </span>
                <span className="rel-health">
                  {h && h.sessions > 0 ? (
                    <>
                      <Meter value={h.crash_free_sessions} width={110} />
                      <b className={`num health-${healthTone(h.crash_free_sessions)}`}>{percent(h.crash_free_sessions)}</b>
                    </>
                  ) : (
                    <span className="faint">no sessions</span>
                  )}
                </span>
                <span className="rel-health">
                  {h && h.users > 0 ? (
                    <>
                      <Meter value={h.crash_free_users} width={110} />
                      <b className={`num health-${healthTone(h.crash_free_users)}`}>{percent(h.crash_free_users)}</b>
                    </>
                  ) : (
                    <span className="faint">—</span>
                  )}
                </span>
                <span className="rel-adopt">
                  {h?.adoption ? (
                    <Tip label={`${compact(h.totalUsers24h ?? 0)} players, ${compact(h.totalSessions24h ?? 0)} sessions in the last 24 hours`}>
                      <span className="rel-adopt-in">
                        <span className="adopt-bar">
                          <motion.span initial={{ width: 0 }} animate={{ width: `${Math.min(100, h.adoption)}%` }} transition={{ duration: 0.7, ease: [0.22, 1, 0.36, 1] }} />
                        </span>
                        <b className="num">{h.adoption.toFixed(h.adoption < 10 ? 1 : 0)}%</b>
                        <span className="faint small">of players</span>
                      </span>
                    </Tip>
                  ) : (
                    <span className="faint">—</span>
                  )}
                </span>
                <span className="r num">{h ? compact(h.sessions) : '—'}</span>
                <span className="r num">{newGroups > 0 ? <span className="badge new">{newGroups}</span> : <span className="faint">0</span>}</span>
                <span>
                  {r.lastDeploy ? (
                    <Tip label={new Date(r.lastDeploy.dateFinished).toLocaleString()}>
                      <span className="chip">{r.lastDeploy.environment}</span>
                    </Tip>
                  ) : (
                    <span className="faint">—</span>
                  )}
                </span>
              </motion.button>
            );
          })}
        </div>
      )}
    </div>
  );
}
