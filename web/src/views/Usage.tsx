import { useQuery } from '@tanstack/react-query';
import { useMemo } from 'react';
import { api, type Outcome } from '../lib/api';
import { compact } from '../lib/format';
import { useProject } from '../lib/project';
import { Link, setQuery, useLocation } from '../lib/router';
import { TimeChart } from '../components/charts';
import { Empty, Loading, Picker } from '../components/ui';

// Outcomes as Relay names them (relay-server/src/services/outcome/mod.rs): what happened to each event.
const OUTCOMES = [
  { key: 'accepted', label: 'Accepted', color: 'var(--bar)', note: 'stored and grouped' },
  { key: 'rate_limited', label: 'Rate limited', color: 'var(--warning)', note: 'refused by this server’s limits' },
  { key: 'filtered', label: 'Filtered', color: '#a1a1aa', note: 'dropped by a server filter' },
  { key: 'client_discard', label: 'Dropped by the game', color: 'var(--regressed)', note: 'discarded by the SDK before sending' },
] as const;

const RANGES = [
  { value: '24h', label: 'Last 24 hours' },
  { value: '7d', label: 'Last 7 days' },
  { value: '14d', label: 'Last 14 days' },
  { value: '30d', label: 'Last 30 days' },
];

export function bucketize(rows: Outcome[], period: string, nowMs = Date.now()) {
  const bucket = period === '24h' ? 3600 : 86400;
  const days = { '24h': 1, '7d': 7, '14d': 14, '30d': 30 }[period] ?? 14;
  const end = Math.floor(nowMs / 1000 / bucket) * bucket;
  const n = period === '24h' ? 24 : days;
  const starts = Array.from({ length: n }, (_, i) => end - (n - 1 - i) * bucket);
  const series: Record<string, [number, number][]> = {};
  for (const o of OUTCOMES) series[o.key] = starts.map((t) => [t, 0]);
  for (const r of rows) {
    const t = Math.floor(Date.parse(r.timestamp) / 1000 / bucket) * bucket;
    const i = starts.indexOf(t);
    const s = series[r.outcome];
    if (i >= 0 && s) s[i][1] += r.quantity;
  }
  return { bucket, series };
}

export function Usage() {
  const { api: apiBase, base } = useProject();
  const { query } = useLocation();
  const period = query.get('statsPeriod') ?? '14d';
  const q = useQuery({
    queryKey: ['stats', apiBase, period],
    queryFn: () => api.get<Outcome[]>(`${apiBase}/stats/?statsPeriod=${period}`),
    refetchInterval: 60_000,
  });
  const data = useMemo(() => (q.data ? bucketize(q.data, period) : null), [q.data, period]);
  const totals = useMemo(() => {
    const t: Record<string, number> = {};
    for (const r of q.data ?? []) t[r.outcome] = (t[r.outcome] ?? 0) + r.quantity;
    return t;
  }, [q.data]);
  const reasons = useMemo(() => {
    const m = new Map<string, { outcome: string; reason: string; category: string; quantity: number }>();
    for (const r of q.data ?? []) {
      if (r.outcome === 'accepted') continue;
      const k = `${r.outcome}|${r.reason}|${r.category}`;
      const e = m.get(k) ?? { outcome: r.outcome, reason: r.reason, category: r.category, quantity: 0 };
      e.quantity += r.quantity;
      m.set(k, e);
    }
    return [...m.values()].sort((a, b) => b.quantity - a.quantity);
  }, [q.data]);
  const all = Object.values(totals).reduce((a, b) => a + b, 0);

  return (
    <div className="page">
      <header className="page-head">
        <div>
          <h1 className="page-title">Usage</h1>
          <p className="page-sub">Every event the game tried to send, and what happened to it. Nothing here counts against a quota.</p>
        </div>
        <div className="page-actions">
          <Picker label="Time range" value={period} options={RANGES} onChange={(v) => setQuery({ statsPeriod: v === '14d' ? null : v })} />
        </div>
      </header>

      {q.isLoading ? (
        <Loading />
      ) : q.isError ? (
        <Empty title="Could not load usage">{String(q.error)}</Empty>
      ) : (
        <>
          <div className="kpis four">
            {OUTCOMES.map((o) => (
              <div key={o.key} className="kpi card static">
                <span className="kpi-label">
                  <span className="sw" style={{ background: o.color }} />
                  {o.label}
                </span>
                <span className="kpi-value num">{compact(totals[o.key] ?? 0)}</span>
                <span className="faint kpi-note">
                  {all > 0 && o.key !== 'accepted' && totals[o.key] ? `${(((totals[o.key] ?? 0) / all) * 100).toFixed(1)}% · ` : ''}
                  {o.note}
                </span>
              </div>
            ))}
          </div>

          <section className="card ov-chart">
            <div className="card-head">
              <h2>Events by outcome</h2>
              <span className="legend">
                {OUTCOMES.map((o) => (
                  <span key={o.key}>
                    <span className="sw" style={{ background: o.color }} /> {o.label}
                  </span>
                ))}
              </span>
            </div>
            {data && <TimeChart stacked height={240} bucket={data.bucket} series={OUTCOMES.map((o) => ({ key: o.key, label: o.label, color: o.color, points: data.series[o.key] }))} />}
          </section>

          <section className="card usage-reasons">
            <div className="card-head">
              <h2>Why events were not stored</h2>
              <Link className="card-link" href={`${base}/settings/keys`}>
                Rate limits
              </Link>
            </div>
            {reasons.length === 0 ? (
              <p className="ov-empty faint">Every event that arrived in this range was stored.</p>
            ) : (
              <div className="reasons">
                {reasons.map((r) => (
                  <div key={`${r.outcome}${r.reason}${r.category}`} className="reason">
                    <span className="sw" style={{ background: OUTCOMES.find((o) => o.key === r.outcome)?.color }} />
                    <span>{OUTCOMES.find((o) => o.key === r.outcome)?.label ?? r.outcome}</span>
                    <span className="mono faint">{r.reason || '—'}</span>
                    <span className="faint">{r.category}</span>
                    <b className="num">{r.quantity.toLocaleString()}</b>
                  </div>
                ))}
              </div>
            )}
          </section>
        </>
      )}
    </div>
  );
}
