import { useInfiniteQuery, useQuery, useQueryClient, type InfiniteData } from '@tanstack/react-query';
import { Check as CheckIcon, ChevronDown, EyeOff, GitMerge, Layers, Search, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { api, type Issue, type Overview, type Page } from '../lib/api';
import { ago, shortCulprit, shortType, splitTitle } from '../lib/format';
import { useHotkeys, useNow } from '../lib/hooks';
import { IGNORE_ESCALATING, IGNORE_OPTIONS, REOPEN, RESOLVE, bulkUpdate, stillMatches, statusAfter, type Change } from '../lib/issueActions';
import { signalLive, useProject } from '../lib/project';
import { Link, navigate, setQuery, useLocation } from '../lib/router';
import { Sparkline } from '../components/charts';
import { toast } from '../components/Toasts';
import { Check, Empty, LevelMark, Menu, MenuItem, MenuLabel, MenuSep, Picker, Skeleton, Tabs, Ticker, Tip } from '../components/ui';
import { AssignMenu, AssigneeAvatar, PriorityMark, PriorityMenu } from '../components/Collab';
import { ViewsMenu, useSavedViews, type SavedView } from '../components/SavedViews';
import { UserRound, Flag } from 'lucide-react';

const TABS = [
  { key: 'unresolved', label: 'Unresolved', q: 'is:unresolved' },
  { key: 'crashes', label: 'Crashes', q: 'is:unresolved is:crash' },
  { key: 'new', label: 'New', q: 'is:new' },
  { key: 'regressed', label: 'Regressed', q: 'is:regressed' },
  { key: 'mine', label: 'Assigned to me', q: 'is:unresolved assigned:me' },
  { key: 'ignored', label: 'Ignored', q: 'is:ignored' },
  { key: 'resolved', label: 'Resolved', q: 'is:resolved' },
  { key: 'all', label: 'All', q: '' },
] as const;
// Built-in tabs, or `view:<id>` for a saved view.
type TabKey = (typeof TABS)[number]['key'] | `view:${string}`;

export const PERIODS = [
  { value: '24h', label: 'Last 24 hours' },
  { value: '7d', label: 'Last 7 days' },
  { value: '14d', label: 'Last 14 days' },
  { value: '30d', label: 'Last 30 days' },
  { value: '90d', label: 'Last 90 days' },
];
const SORTS = [
  { value: 'date', label: 'Last seen' },
  { value: 'priority', label: 'Priority' },
  { value: 'freq', label: 'Events' },
  { value: 'user', label: 'Players' },
  { value: 'new', label: 'First seen' },
];

/** Environments seen in the project, for the environment picker. */
export function useEnvironments(apiBase: string) {
  return useQuery({
    queryKey: ['environments', apiBase],
    queryFn: async () => (await api.get<{ name: string }[]>(`${apiBase}/environments/`)).map((e) => e.name),
    staleTime: 60_000,
  });
}

export function EnvPicker({ value, apiBase }: { value: string; apiBase: string }) {
  const envs = useEnvironments(apiBase).data ?? [];
  return (
    <Picker
      label="Environment"
      value={value}
      options={[{ value: '', label: 'All environments' }, ...envs.map((e) => ({ value: e, label: e }))]}
      onChange={(v) => setQuery({ environment: v || null })}
      icon={<Layers size={14} />}
    />
  );
}

const sig = (i: Issue) => `${i.count}:${i.userCount}:${i.status}:${i.substatus}`;

export function Issues() {
  const { api: apiBase, base } = useProject();
  const { query } = useLocation();
  const qc = useQueryClient();
  const tab = (query.get('tab') ?? 'unresolved') as TabKey;
  const search = query.get('query') ?? '';
  const env = query.get('environment') ?? '';
  const period = query.get('statsPeriod') ?? '14d';
  const sort = query.get('sort') ?? 'date';
  const trend = period === '24h' ? '24h' : '14d';
  const { views, starred } = useSavedViews();
  const activeView = tab.startsWith('view:') ? (views.find((v) => `view:${v.id}` === tab) ?? null) : null;
  const t: { key: string; label: string; q: string } = activeView ? { key: tab, label: activeView.name, q: activeView.query } : (TABS.find((x) => x.key === tab) ?? TABS[0]);
  const openView = (v: SavedView) =>
    setQuery({ tab: `view:${v.id}`, query: null, sort: v.querySort === 'date' ? null : v.querySort, environment: v.environments[0] ?? null });

  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [cursor, setCursor] = useState(-1);
  const [text, setText] = useState(search);
  const searchRef = useRef<HTMLInputElement>(null);
  const known = useRef<Map<string, string> | null>(null);
  const [fresh, setFresh] = useState<Set<string>>(new Set());
  const now = useNow(5000);

  useEffect(() => setText(search), [search]);
  useEffect(() => {
    setSelected(new Set());
    setCursor(-1);
    known.current = null;
  }, [tab, search, env, period, sort]);

  const params = useMemo(() => {
    const p = new URLSearchParams({ query: [t.q, search].filter(Boolean).join(' '), statsPeriod: period, groupStatsPeriod: trend, sort, limit: '50' });
    if (env) p.set('environment', env);
    return p.toString();
  }, [t.q, search, period, trend, sort, env]);
  const key = ['issues', apiBase, params];

  const list = useInfiniteQuery({
    queryKey: key,
    queryFn: ({ pageParam }) => api.page<Issue>(`${apiBase}/issues/?${params}${pageParam ? `&cursor=${encodeURIComponent(pageParam)}` : ''}`),
    initialPageParam: '' as string,
    getNextPageParam: (last) => last.next ?? undefined,
    refetchInterval: 20_000,
  });
  const issues = useMemo(() => list.data?.pages.flatMap((p) => p.items) ?? [], [list.data]);

  // Tab counts come from the overview (unresolved) and a cheap count-only query per tab is not
  // available, so only the unresolved total is shown, as Sentry does in its sidebar.
  const overview = useQuery({
    queryKey: ['overview', apiBase, '24h', ''],
    queryFn: () => api.get<Overview>(`${apiBase}/overview/?statsPeriod=24h`),
    refetchInterval: 30_000,
  });

  // Highlight what a live refresh changed; ping the logo when something did.
  useEffect(() => {
    if (!list.data) return;
    const next = new Map(issues.map((i) => [i.id, sig(i)]));
    if (known.current) {
      const changed = new Set<string>();
      for (const i of issues) if (known.current.get(i.id) !== sig(i)) changed.add(i.id);
      if (changed.size) {
        setFresh(changed);
        signalLive();
        const tm = setTimeout(() => setFresh(new Set()), 2400);
        known.current = next;
        return () => clearTimeout(tm);
      }
    }
    known.current = next;
  }, [list.data, issues]);

  async function apply(ids: string[], change: Change, opts: { undo?: Change } = {}) {
    if (!ids.length) return;
    const after = statusAfter(change.body);
    // Rows that no longer belong to this tab leave at once; the server confirms after.
    if (after && !stillMatches(tab, after)) {
      qc.setQueryData<InfiniteData<Page<Issue>>>(key, (d) =>
        d ? { ...d, pages: d.pages.map((p) => ({ ...p, items: p.items.filter((i) => !ids.includes(i.id)) })) } : d,
      );
      if (known.current) for (const id of ids) known.current.delete(id);
    }
    setSelected(new Set());
    try {
      await bulkUpdate(apiBase, ids, change.body);
      const n = ids.length;
      const undo = opts.undo;
      toast(n === 1 ? change.done : `${change.done}: ${n} issues`, {
        action: undo
          ? {
              label: 'Undo',
              run: async () => {
                await bulkUpdate(apiBase, ids, undo.body);
                void qc.invalidateQueries({ queryKey: ['issues', apiBase] });
                void qc.invalidateQueries({ queryKey: ['overview', apiBase] });
              },
            }
          : undefined,
      });
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    }
    void qc.invalidateQueries({ queryKey: ['issues', apiBase] });
    void qc.invalidateQueries({ queryKey: ['overview', apiBase] });
  }

  async function merge(ids: string[]) {
    try {
      await bulkUpdate(apiBase, ids, { merge: 1 });
      toast(`Merged ${ids.length} issues`);
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    }
    setSelected(new Set());
    void qc.invalidateQueries({ queryKey: ['issues', apiBase] });
  }

  const focused = () => (selected.size ? [...selected] : issues[cursor] ? [issues[cursor].id] : []);
  const undoFor = (c: Change) => (c === REOPEN ? undefined : REOPEN);
  const move = (d: number) => {
    setCursor((c) => {
      const n = Math.max(0, Math.min(issues.length - 1, c + d));
      requestAnimationFrame(() => document.querySelector(`[data-row="${n}"]`)?.scrollIntoView({ block: 'nearest' }));
      return n;
    });
  };
  const toggle = (id: string) =>
    setSelected((s) => {
      const n = new Set(s);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });

  useHotkeys({
    j: () => move(1),
    ArrowDown: () => move(1),
    k: () => move(-1),
    ArrowUp: () => move(-1),
    Enter: () => issues[cursor] && navigate(`${base}/issues/${issues[cursor].id}`),
    o: () => issues[cursor] && navigate(`${base}/issues/${issues[cursor].id}`),
    x: () => issues[cursor] && toggle(issues[cursor].id),
    r: () => void apply(focused(), RESOLVE, { undo: undoFor(RESOLVE) }),
    i: () => void apply(focused(), IGNORE_ESCALATING, { undo: REOPEN }),
    u: () => void apply(focused(), REOPEN),
    Escape: () => setSelected(new Set()),
    '/': () => searchRef.current?.focus(),
  });

  const allChecked = issues.length > 0 && selected.size === issues.length;
  const updated = list.dataUpdatedAt ? Math.max(0, Math.round((now - list.dataUpdatedAt) / 1000)) : null;

  return (
    <div className="page issues-page">
      <header className="page-head">
        <div>
          <h1 className="page-title">Issues</h1>
          <p className="page-sub live-line">
            <span className="live-dot" />
            Live{updated !== null && <> · updated {updated < 10 ? 'just now' : ago(new Date(list.dataUpdatedAt).toISOString(), now)}</>}
          </p>
        </div>
        <div className="page-actions">
          <EnvPicker value={env} apiBase={apiBase} />
          <Picker label="Time range" value={period} options={PERIODS} onChange={(v) => setQuery({ statsPeriod: v === '14d' ? null : v })} />
        </div>
      </header>

      <div className="toolbar">
        <Tabs
          id="issues"
          value={tab}
          onChange={(k) => {
            const v = starred.find((x) => `view:${x.id}` === k);
            if (v) openView(v);
            else setQuery({ tab: k === 'unresolved' ? null : k });
          }}
          items={[
            ...TABS.map((x) => ({ key: x.key as TabKey, label: x.label, count: x.key === 'unresolved' ? overview.data?.unresolvedIssues : undefined })),
            ...starred.map((v) => ({ key: `view:${v.id}` as TabKey, label: v.name })),
          ]}
        />
        <form
          className="search"
          onSubmit={(e) => {
            e.preventDefault();
            setQuery({ query: text.trim() || null });
            searchRef.current?.blur();
          }}
        >
          <Search size={15} className="search-ic" />
          <input
            ref={searchRef}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => e.key === 'Escape' && (setText(search), e.currentTarget.blur())}
            placeholder="Search  ·  release:1.2  os.name:Windows  is:crash"
            spellCheck={false}
          />
          {search ? (
            <button type="button" className="search-clear" aria-label="Clear search" onClick={() => setQuery({ query: null })}>
              <X size={14} />
            </button>
          ) : (
            <span className="kbd">/</span>
          )}
        </form>
        <Picker label="Sort by" value={sort} options={SORTS} onChange={(v) => setQuery({ sort: v === 'date' ? null : v })} width={170} />
        <ViewsMenu current={{ query: [t.q, search].filter(Boolean).join(' '), sort, environment: env }} active={activeView} onOpen={openView} />
      </div>

      <div className="itable" role="table">
        <div className="irow ihead" role="row">
          <span className="c-check">
            <Check
              checked={allChecked}
              indeterminate={selected.size > 0 && !allChecked}
              onChange={() => setSelected(allChecked || selected.size ? new Set() : new Set(issues.map((i) => i.id)))}
              label="Select all"
            />
          </span>
          <span className="c-main">Issue</span>
          <span className="c-trend">{trend === '24h' ? 'Last 24 hours' : 'Last 14 days'}</span>
          <span className="c-num">Events</span>
          <span className="c-num">Players</span>
          <span className="c-seen">Seen</span>
        </div>

        {list.isLoading && <SkeletonRows />}
        {list.isError && <Empty title="Could not load issues">{String(list.error)}</Empty>}
        {list.isSuccess && issues.length === 0 && <EmptyList tab={tab} search={search} />}

        <AnimatePresence initial={false}>
          {issues.map((i, idx) => (
            <IssueRow
              key={i.id}
              issue={i}
              index={idx}
              base={base}
              trend={trend}
              now={now}
              cursor={cursor === idx}
              selected={selected.has(i.id)}
              fresh={fresh.has(i.id)}
              onToggle={() => toggle(i.id)}
              onResolve={() => void apply([i.id], i.status === 'unresolved' ? RESOLVE : REOPEN, { undo: i.status === 'unresolved' ? REOPEN : undefined })}
              onIgnore={() => void apply([i.id], IGNORE_ESCALATING, { undo: REOPEN })}
            />
          ))}
        </AnimatePresence>
      </div>

      {list.hasNextPage && (
        <div className="more">
          <button className="btn" onClick={() => list.fetchNextPage()} disabled={list.isFetchingNextPage}>
            {list.isFetchingNextPage ? 'Loading…' : 'Show more'}
          </button>
        </div>
      )}

      <AnimatePresence>
        {selected.size > 0 && (
          <motion.div
            className="bulkbar"
            initial={{ y: 24, opacity: 0, scale: 0.97 }}
            animate={{ y: 0, opacity: 1, scale: 1 }}
            exit={{ y: 16, opacity: 0, scale: 0.98, transition: { duration: 0.15 } }}
            transition={{ type: 'spring', stiffness: 480, damping: 34 }}
          >
            <span className="bulk-n">
              <Ticker value={selected.size} /> selected
            </span>
            <span className="bulk-sep" />
            {tab === 'resolved' || tab === 'ignored' ? (
              <button className="bulk-btn" onClick={() => void apply([...selected], REOPEN)}>
                Reopen <span className="kbd">u</span>
              </button>
            ) : (
              <button className="bulk-btn" onClick={() => void apply([...selected], RESOLVE, { undo: REOPEN })}>
                <CheckIcon size={14} /> Resolve <span className="kbd">r</span>
              </button>
            )}
            <Menu
              align="center"
              width={220}
              trigger={
                <button className="bulk-btn">
                  <EyeOff size={14} /> Ignore <ChevronDown size={13} />
                </button>
              }
            >
              {IGNORE_OPTIONS.map((g, gi) => (
                <div key={gi}>
                  {gi > 0 && <MenuSep />}
                  {g.group && <MenuLabel>{g.group}</MenuLabel>}
                  {g.items.map((it) => (
                    <MenuItem key={it.label} hint={it.hint} onSelect={() => void apply([...selected], it.change, { undo: REOPEN })}>
                      {it.label}
                    </MenuItem>
                  ))}
                </div>
              ))}
            </Menu>
            <AssignMenu
              current={null}
              onAssign={(v, label) => void apply([...selected], { body: { assignedTo: v }, done: v ? `Assigned to ${label}` : 'Unassigned' })}
              trigger={
                <button className="bulk-btn">
                  <UserRound size={14} /> Assign
                </button>
              }
            />
            <PriorityMenu
              current={undefined}
              onChange={(p) => void apply([...selected], { body: { priority: p }, done: `Priority set to ${p}` })}
              trigger={
                <button className="bulk-btn">
                  <Flag size={14} /> Priority
                </button>
              }
            />
            <Tip label={selected.size < 2 ? 'Select two or more issues to merge' : 'Merge into one issue'}>
              <span>
                <button className="bulk-btn" disabled={selected.size < 2} onClick={() => void merge([...selected])}>
                  <GitMerge size={14} /> Merge
                </button>
              </span>
            </Tip>
            <span className="bulk-sep" />
            <button className="bulk-x" aria-label="Clear selection" onClick={() => setSelected(new Set())}>
              <X size={15} />
            </button>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

function IssueRow({
  issue: i,
  index,
  base,
  trend,
  now,
  cursor,
  selected,
  fresh,
  onToggle,
  onResolve,
  onIgnore,
}: {
  issue: Issue;
  index: number;
  base: string;
  trend: string;
  now: number;
  cursor: boolean;
  selected: boolean;
  fresh: boolean;
  onToggle: () => void;
  onResolve: () => void;
  onIgnore: () => void;
}) {
  const title = splitTitle(i.title, i.metadata?.type);
  const href = `${base}/issues/${i.id}`;
  const points = i.stats?.[trend] ?? [];
  const firstRel = i.firstRelease?.version.split('@').pop();
  return (
    <motion.div
      layout="position"
      role="row"
      data-row={index}
      className={`irow ibody ${cursor ? 'cursor' : ''} ${selected ? 'selected' : ''} ${fresh ? 'fresh' : ''}`}
      initial={{ opacity: 0, y: -6 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, x: 24, height: 0, paddingTop: 0, paddingBottom: 0, transition: { duration: 0.32, ease: [0.4, 0, 0.2, 1] } }}
      transition={{ duration: 0.3, ease: [0.22, 1, 0.36, 1] }}
      onClick={(e) => {
        if ((e.target as HTMLElement).closest('a,button')) return;
        if (e.metaKey || e.ctrlKey) window.open(href, '_blank');
        else navigate(href);
      }}
    >
      <span className="c-check">
        <Check checked={selected} onChange={onToggle} label={`Select ${i.shortId}`} />
      </span>
      <span className="c-main">
        <span className="i-title">
          <LevelMark level={i.level} crash={i.isCrash} />
          <Link href={href} className="i-type">
            {title.type ? shortType(title.type) : title.value}
          </Link>
          {title.type && title.value && <span className="i-value">{title.value}</span>}
        </span>
        <span className="i-meta">
          <PriorityMark priority={i.priority} />
          <span className="mono i-short">{i.shortId}</span>
          {i.isCrash && <span className="badge crash">Crash</span>}
          {i.substatus === 'regressed' && <span className="badge regressed">Regressed</span>}
          {i.substatus === 'new' && <span className="badge new">New</span>}
          {i.substatus === 'escalating' && <span className="badge escalating">Escalating</span>}
          {i.status === 'resolved' && <span className="badge good">Resolved</span>}
          {i.status === 'ignored' && <span className="badge outline">Ignored</span>}
          {i.culprit && (
            <span className="i-culprit mono" title={i.culprit}>
              {shortCulprit(i.culprit)}
            </span>
          )}
          {firstRel && <span className="i-rel">since {firstRel}</span>}
        </span>
      </span>
      <span className="c-trend">
        <Sparkline points={points} width={trend === '24h' ? 120 : 112} height={24} tone={i.isCrash ? 'crash' : 'ink'} />
      </span>
      <span className="c-num">
        <Ticker value={Number(i.count)} className="i-count" />
      </span>
      <span className="c-num">
        <Ticker value={i.userCount} className="i-users" />
      </span>
      <span className="c-seen">
        <span className="seen-last" title={new Date(i.lastSeen).toLocaleString()}>
          {ago(i.lastSeen, now)}
        </span>
        {i.assignedTo && (
          <span className="seen-assignee">
            <AssigneeAvatar actor={i.assignedTo} size={18} />
          </span>
        )}
        <span className="seen-first" title={new Date(i.firstSeen).toLocaleString()}>
          {ago(i.firstSeen, now) === 'just now' ? 'new' : `${ago(i.firstSeen, now).replace(' ago', '')} old`}
        </span>
        <span className="row-actions">
          <Tip label={i.status === 'unresolved' ? 'Resolve' : 'Reopen'} kbd={i.status === 'unresolved' ? 'r' : 'u'}>
            <button className="btn xs icon" onClick={onResolve} aria-label={i.status === 'unresolved' ? 'Resolve' : 'Reopen'}>
              {i.status === 'unresolved' ? <CheckIcon size={14} /> : <span style={{ fontSize: 11, fontWeight: 600 }}>↺</span>}
            </button>
          </Tip>
          {i.status === 'unresolved' && (
            <Tip label="Ignore until it escalates" kbd="i">
              <button className="btn xs icon" onClick={onIgnore} aria-label="Ignore">
                <EyeOff size={13} />
              </button>
            </Tip>
          )}
        </span>
      </span>
    </motion.div>
  );
}

function SkeletonRows() {
  return (
    <>
      {Array.from({ length: 6 }, (_, k) => (
        <div key={k} className="irow ibody skel">
          <span className="c-check" />
          <span className="c-main" style={{ display: 'grid', gap: 8 }}>
            <Skeleton w={`${40 + ((k * 17) % 35)}%`} h={13} />
            <Skeleton w={`${25 + ((k * 13) % 30)}%`} h={10} />
          </span>
          <span className="c-trend">
            <Skeleton w={110} h={20} />
          </span>
          <span className="c-num">
            <Skeleton w={28} h={12} />
          </span>
          <span className="c-num">
            <Skeleton w={20} h={12} />
          </span>
          <span className="c-seen">
            <Skeleton w={52} h={12} />
          </span>
        </div>
      ))}
    </>
  );
}

function EmptyList({ tab, search }: { tab: string; search: string }) {
  if (search) return <Empty title="No issues match this search">Try fewer terms, another tab, or a longer time range.</Empty>;
  const text: Record<string, [string, string]> = {
    unresolved: ['Nothing to fix', 'No unresolved issues in this range. New errors and crashes appear here the moment they arrive.'],
    crashes: ['No crashes', 'No unresolved native crashes or fatal errors in this range.'],
    new: ['No new issues', 'Issues seen for the first time show up here.'],
    regressed: ['No regressions', 'Resolved issues that come back show up here.'],
    mine: ['Nothing on your plate', 'Unresolved issues assigned to you show up here. Assign one from its page or from the list.'],
    ignored: ['Nothing ignored', 'Ignored issues wait here until they escalate or their time runs out.'],
    resolved: ['Nothing resolved yet', 'Resolved issues stay here; if one comes back it reopens as a regression.'],
    all: ['No issues', 'Point the game’s DSN at this server to start collecting.'],
  };
  const [title, body] = text[tab] ?? text.all;
  return (
    <Empty title={title} icon={<CheckIcon size={20} />}>
      {body}
    </Empty>
  );
}

