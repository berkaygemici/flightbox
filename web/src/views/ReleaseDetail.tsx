import { useQuery } from '@tanstack/react-query';
import { ArrowLeft, ChevronRight, GitCommitHorizontal, Rocket } from 'lucide-react';
import { api, type Commit, type Deploy, type Health, type Issue, type Release } from '../lib/api';
import { ago, compact, dateTime, percent, shortCulprit, shortType, splitTitle } from '../lib/format';
import { useNow } from '../lib/hooks';
import { useProject } from '../lib/project';
import { Link, useLocation } from '../lib/router';
import { Empty, LevelMark, Loading, Meter, healthTone } from '../components/ui';
import { EnvPicker } from './Issues';
import { splitVersion } from './Releases';

export function ReleaseDetail({ version }: { version: string }) {
  const { org, slug, base, api: apiBase } = useProject();
  const { query } = useLocation();
  const env = query.get('environment') ?? '';
  const now = useNow();
  const v = encodeURIComponent(version);
  const rel = useQuery({ queryKey: ['release', org, version], queryFn: () => api.get<Release>(`/organizations/${org}/releases/${v}/`) });
  const health = useQuery({
    queryKey: ['release-health', org, slug, version, env],
    queryFn: () => api.get<Health>(`/projects/${org}/${slug}/releases/${v}/health/?statsPeriod=90d${env ? `&environment=${encodeURIComponent(env)}` : ''}`),
  });
  const newIssues = useQuery({
    queryKey: ['issues', apiBase, 'release-new', version],
    queryFn: () => api.get<Issue[]>(`${apiBase}/issues/?query=${encodeURIComponent(`firstRelease:"${version}"`)}&sort=freq&limit=25&statsPeriod=90d`),
  });
  const seen = useQuery({
    queryKey: ['issues', apiBase, 'release-seen', version],
    queryFn: () => api.get<Issue[]>(`${apiBase}/issues/?query=${encodeURIComponent(`release:"${version}" is:unresolved`)}&sort=freq&limit=25&statsPeriod=90d`),
  });
  const commits = useQuery({ queryKey: ['release-commits', org, version], queryFn: () => api.get<Commit[]>(`/organizations/${org}/releases/${v}/commits/`) });
  const deploys = useQuery({ queryKey: ['release-deploys', org, version], queryFn: () => api.get<Deploy[]>(`/organizations/${org}/releases/${v}/deploys/`) });

  if (rel.isLoading) return <Loading />;
  if (rel.isError || !rel.data)
    return (
      <div className="page">
        <Empty title="Release not found" action={<Link className="btn" href={`${base}/releases`}>All releases</Link>}>
          {version}
        </Empty>
      </div>
    );
  const r = rel.data;
  const { pkg, ver } = splitVersion(r.version);
  const h = health.data;

  return (
    <div className="page">
      <nav className="crumbs">
        <Link href={`${base}/releases`} className="crumbs-back">
          <ArrowLeft size={14} /> Releases
        </Link>
        <ChevronRight size={13} className="faint" />
        <span className="mono">{ver}</span>
      </nav>
      <header className="page-head">
        <div>
          <h1 className="page-title mono rel-title">{ver}</h1>
          <p className="page-sub">
            {pkg && <span className="mono">{pkg} · </span>}
            created {ago(r.dateCreated, now)}
            {r.firstEvent && <> · first event {ago(r.firstEvent, now)}</>}
            {r.lastEvent && <> · last event {ago(r.lastEvent, now)}</>}
          </p>
        </div>
        <div className="page-actions">
          <EnvPicker value={env} apiBase={apiBase} />
        </div>
      </header>

      <div className="rel-health-grid">
        <HealthCard label="Crash-free sessions" value={h?.crash_free_sessions} sub={h ? `${compact(h.crashed)} crashed of ${compact(h.sessions)}` : ''} />
        <HealthCard label="Crash-free players" value={h?.crash_free_users} sub={h ? `${compact(h.crashed_users)} of ${compact(h.users)} players crashed` : ''} />
        <div className="card rel-counts">
          {[
            ['Players (24h)', h?.adoption != null ? `${h.adoption.toFixed(1)}%` : undefined],
            ['Sessions (24h)', h?.sessionsAdoption != null ? `${h.sessionsAdoption.toFixed(1)}%` : undefined],
            ['Sessions', h?.sessions],
            ['Players', h?.users],
            ['Errored', h?.errored],
            ['Abnormal', h?.abnormal],
            ['Unhandled', h?.unhandled],
            ['Crashed', h?.crashed],
          ].map(([k, val]) => (
            <div key={k as string}>
              <span className="eyebrow">{k}</span>
              <b className="num">{val === undefined ? '—' : typeof val === 'string' ? val : compact(val as number)}</b>
            </div>
          ))}
        </div>
      </div>

      <div className="ov-grid two">
        <IssueList title="New in this release" issues={newIssues.data} loading={newIssues.isLoading} empty="No issue was first seen in this release." />
        <IssueList title="Unresolved, seen in this release" issues={seen.data} loading={seen.isLoading} empty="No unresolved issue was seen in this release." />
      </div>

      <div className="ov-grid two">
        <section className="card">
          <div className="card-head">
            <h2>
              <GitCommitHorizontal size={14} /> Commits <span className="count">{commits.data?.length ?? ''}</span>
            </h2>
          </div>
          {!commits.data?.length ? (
            <p className="ov-empty faint">
              None recorded. The build adds them with <code>sentry-cli releases set-commits --auto</code>.
            </p>
          ) : (
            <ul className="commits">
              {commits.data.slice(0, 30).map((c) => (
                <li key={c.id}>
                  <span className="mono commit-id">{c.id.slice(0, 7)}</span>
                  <span className="commit-msg">{c.message?.split('\n')[0] ?? ''}</span>
                  <span className="faint">{c.author?.name ?? ''}</span>
                </li>
              ))}
            </ul>
          )}
        </section>
        <section className="card">
          <div className="card-head">
            <h2>
              <Rocket size={14} /> Deploys <span className="count">{deploys.data?.length ?? ''}</span>
            </h2>
          </div>
          {!deploys.data?.length ? (
            <p className="ov-empty faint">
              None recorded. <code>sentry-cli deploys new -e production</code> marks one.
            </p>
          ) : (
            <ul className="deploys">
              {deploys.data.map((d) => (
                <li key={d.id}>
                  <span className="chip">{d.environment}</span>
                  {d.name && <span>{d.name}</span>}
                  <span className="faint" title={dateTime(d.dateFinished)}>
                    {ago(d.dateFinished, now)}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </section>
      </div>
    </div>
  );
}

function HealthCard({ label, value, sub }: { label: string; value: number | null | undefined; sub: string }) {
  return (
    <div className="card rel-hcard">
      <span className="eyebrow">{label}</span>
      <span className={`health-big health-${healthTone(value)}`}>{value === undefined ? '—' : percent(value)}</span>
      <Meter value={value} width={220} />
      <span className="faint">{sub}</span>
    </div>
  );
}

function IssueList({ title, issues, loading, empty }: { title: string; issues?: Issue[]; loading: boolean; empty: string }) {
  const { base } = useProject();
  return (
    <section className="card ov-issues">
      <div className="card-head">
        <h2>
          {title} <span className="count">{issues?.length ?? ''}</span>
        </h2>
      </div>
      {loading ? (
        <Loading />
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
                    <span className="faint">{compact(i.userCount)} players</span>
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
