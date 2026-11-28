import * as TT from '@radix-ui/react-tooltip';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { MotionConfig, motion } from 'motion/react';
import { useEffect, useMemo } from 'react';
import { ApiError, setUnauthorizedHandler } from './lib/api';
import { ProjectContext, makeProjectCtx } from './lib/project';
import { Link, navigate, useLocation, type Route } from './lib/router';
import { useSession } from './lib/session';
import { Mark } from './components/Logo';
import { Shell } from './components/Shell';
import { Empty } from './components/ui';
import { Login } from './views/Login';
import { Overview } from './views/Overview';
import { Issues } from './views/Issues';
import { IssueDetail } from './views/IssueDetail';
import { Releases } from './views/Releases';
import { ReleaseDetail } from './views/ReleaseDetail';
import { Feedback } from './views/Feedback';
import { Usage } from './views/Usage';
import { Settings } from './views/Settings';
import { Setup } from './views/Setup';
import { NewProject } from './views/NewProject';
import { GetStarted } from './views/GetStarted';

const queryClient = new QueryClient({
  defaultOptions: {
    queries: {
      staleTime: 15_000,
      refetchOnWindowFocus: true,
      retry: (n, e) => !(e instanceof ApiError && e.status < 500) && n < 2,
    },
  },
});

export function App() {
  useEffect(() => {
    setUnauthorizedHandler(() => {
      queryClient.setQueryData(['session'], null);
      // The sign-in and first-run pages are reachable without a session.
      if (location.pathname !== '/login' && location.pathname !== '/setup') navigate(`/login?next=${encodeURIComponent(location.pathname + location.search)}`, { replace: true });
    });
  }, []);
  return (
    <QueryClientProvider client={queryClient}>
      <MotionConfig reducedMotion="user">
        <TT.Provider delayDuration={350} skipDelayDuration={150}>
          <Root />
        </TT.Provider>
      </MotionConfig>
    </QueryClientProvider>
  );
}

function Boot() {
  return (
    <div className="boot">
      <Mark size={40} animate />
    </div>
  );
}

function Root() {
  const { route, path, search } = useLocation();
  const session = useSession();

  useEffect(() => {
    if (route.name === 'login' || route.name === 'setup' || session.isLoading) return;
    if (session.data === null) navigate(`/login?next=${encodeURIComponent(path + search)}`, { replace: true });
    else if (route.name === 'home' && session.data) {
      const p = session.data.projects[0];
      // No game yet: start by adding one.
      navigate(p ? `/${p.organization.slug}/${p.slug}` : '/new', { replace: true });
    }
  }, [route.name, session.data, session.isLoading, path, search]);

  if (route.name === 'login') return <Login />;
  if (route.name === 'setup') return <Setup />;
  if (session.isError)
    return (
      <div className="boot">
        <Empty title="Could not reach the server">{String(session.error)}</Empty>
      </div>
    );
  if (!session.data) return <Boot />;
  if (!('org' in route)) {
    if (route.name === 'new-project') return <NewProject />;
    if (route.name === 'home') return <Boot />;
    return <NotFound />;
  }
  return <ProjectRoot route={route} />;
}

function ProjectRoot({ route }: { route: Extract<Route, { org: string }> }) {
  const session = useSession();
  const project = session.data?.projects.find((p) => p.organization.slug === route.org && p.slug === route.project);
  const ctx = useMemo(() => (project ? makeProjectCtx(project) : null), [project]);
  if (!ctx) return <NoSuchProject org={route.org} project={route.project} />;
  // A view fades in when the section or the thing it shows changes; filters do not re-animate.
  const key = route.name === 'issue' ? `issue-${route.id}` : route.name === 'release' ? `release-${route.version}` : route.name;
  return (
    <ProjectContext.Provider value={ctx}>
      <Shell>
        <motion.div key={key} initial={{ opacity: 0, y: 6 }} animate={{ opacity: 1, y: 0 }} transition={{ duration: 0.28, ease: [0.22, 1, 0.36, 1] }}>
          <View route={route} />
        </motion.div>
      </Shell>
    </ProjectContext.Provider>
  );
}

function View({ route }: { route: Extract<Route, { org: string }> }) {
  switch (route.name) {
    case 'overview':
      return <Overview />;
    case 'get-started':
      return <GetStarted />;
    case 'issues':
      return <Issues />;
    case 'issue':
      return <IssueDetail id={route.id} tab={route.tab} />;
    case 'releases':
      return <Releases />;
    case 'release':
      return <ReleaseDetail version={route.version} />;
    case 'feedback':
      return <Feedback />;
    case 'usage':
      return <Usage />;
    case 'settings':
      return <Settings tab={route.tab} />;
  }
}

/** A link to a game this account cannot see (an old bookmark, another server): offer the ones it can. */
function NoSuchProject({ org, project }: { org: string; project: string }) {
  const { data } = useSession();
  const projects = data?.projects ?? [];
  return (
    <div className="boot">
      <div className="nsp">
        <Empty title={`No game “${org}/${project}” here`}>
          {projects.length ? 'It may be on another server, or you may not have access. Your games:' : 'You have no games on this server yet.'}
        </Empty>
        <div className="nsp-list">
          {projects.map((p) => (
            <Link key={p.id} className="nsp-item" href={`/${p.organization.slug}/${p.slug}`}>
              <span className="proj-glyph">{p.name.slice(0, 2).toUpperCase()}</span>
              <span className="nsp-t">
                <strong>{p.name}</strong>
                <span className="faint">{p.organization.slug}</span>
              </span>
            </Link>
          ))}
          <Link className="nsp-item add" href="/new">
            <span className="proj-glyph add">+</span>
            <span className="nsp-t">
              <strong>Add a game</strong>
              <span className="faint">New DSN, issues and alerts</span>
            </span>
          </Link>
        </div>
      </div>
    </div>
  );
}

function NotFound() {
  return (
    <div className="boot">
      <Empty title="Nothing here" action={<Link className="btn" href="/">Go home</Link>}>
        This page does not exist, or you do not have access to it.
      </Empty>
    </div>
  );
}
