import { useQuery, useQueryClient } from '@tanstack/react-query';
import {
  AppWindow,
  ArrowLeft,
  Box,
  Check as CheckIcon,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronsLeft,
  ChevronsRight,
  Code2,
  Copy,
  Cpu,
  Download,
  Eye,
  EyeOff,
  FileCode2,
  Gamepad2,
  Link2,
  Lock,
  Monitor,
  Paperclip,
  RotateCcw,
  Search,
  Trash2,
  User as UserIcon,
} from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { type ReactNode, useEffect, useMemo, useState } from 'react';
import { api, type Breadcrumb, type Event, type EventSummary, type ExceptionValue, type Feedback, type Issue, type Thread } from '../lib/api';
import { ago, bytes, compact, dateTime, dropRepeat, shortCulprit, shortType, splitTitle } from '../lib/format';
import { useCopy, useHotkeys, useNow } from '../lib/hooks';
import { IGNORE_ESCALATING, IGNORE_OPTIONS, REOPEN, RESOLVE, RESOLVE_CURRENT, RESOLVE_NEXT, type Change } from '../lib/issueActions';
import { useProject } from '../lib/project';
import { Link, navigate, setQuery, useLocation } from '../lib/router';
import { useMe } from '../lib/session';
import { TimeChart } from '../components/charts';
import { StackTrace } from '../components/StackTrace';
import { toast } from '../components/Toasts';
import { Empty, LevelMark, Loading, Menu, MenuItem, MenuLabel, MenuSep, Skeleton, Ticker, Tip } from '../components/ui';
import { ActivityTab, AssignMenu, IssueLinks, PriorityMark, PriorityMenu, initials } from '../components/Collab';
import { AttachmentViewer, attachmentKind, type AttachmentRef } from '../components/AttachmentViewer';
import { MergedHashes, useIssueHashes } from '../components/MergedHashes';
import { SuspectCommits } from '../components/SuspectCommits';

const shortRel = (v: string | undefined | null) => (v ? v.split('@').pop() : '');

export function IssueDetail({ id, tab }: { id: string; tab: string }) {
  const { org, base, api: apiBase } = useProject();
  const qc = useQueryClient();
  const issueKey = ['issue', org, id];
  const issueQ = useQuery({
    queryKey: issueKey,
    queryFn: () => api.get<Issue>(`/organizations/${org}/issues/${id}/`),
    refetchInterval: 30_000,
  });
  const issue = issueQ.data;
  const feedbackQ = useQuery({
    queryKey: ['issue-feedback', org, issue?.id],
    queryFn: () => api.get<Feedback[]>(`/organizations/${org}/issues/${issue!.id}/user-feedback/`),
    enabled: !!issue,
  });
  const [busy, setBusy] = useState(false);
  // Shown as a tab once an issue holds more than one fingerprint (after a merge).
  const hashesQ = useIssueHashes(issue?.id ?? id);

  // A merged issue answers as the one it was merged into, and a short id as its number: the URL
  // follows, so links and the event navigation use one canonical address.
  useEffect(() => {
    if (issue && issue.id !== id) {
      const rest = tab === 'details' ? '' : `/${tab}`;
      navigate(`${base}/issues/${issue.id}${rest}${location.search}`, { replace: true });
    }
  }, [issue, id, base, tab]);

  async function change(c: Change, undo?: Change) {
    if (!issue) return;
    setBusy(true);
    try {
      const updated = await api.put<Partial<Issue>>(`/organizations/${org}/issues/${issue.id}/`, c.body);
      qc.setQueryData<Issue>(issueKey, (old) => (old ? { ...old, ...updated } : old));
      toast(c.done, {
        action: undo
          ? {
              label: 'Undo',
              run: async () => {
                const u = await api.put<Partial<Issue>>(`/organizations/${org}/issues/${issue.id}/`, undo.body);
                qc.setQueryData<Issue>(issueKey, (old) => (old ? { ...old, ...u } : old));
                void qc.invalidateQueries({ queryKey: issueKey });
              },
            }
          : undefined,
      });
      void qc.invalidateQueries({ queryKey: issueKey });
      void qc.invalidateQueries({ queryKey: ['issues', apiBase] });
      void qc.invalidateQueries({ queryKey: ['overview', apiBase] });
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    } finally {
      setBusy(false);
    }
  }

  /** Assignment and priority: applied, then the issue refreshed. */
  async function quick(body: Record<string, unknown>, done: string) {
    if (!issue) return;
    try {
      const updated = await api.put<Partial<Issue>>(`/organizations/${org}/issues/${issue.id}/`, body);
      qc.setQueryData<Issue>(issueKey, (old) => (old ? { ...old, ...updated } : old));
      toast(done);
      void qc.invalidateQueries({ queryKey: issueKey });
      void qc.invalidateQueries({ queryKey: ['issues', apiBase] });
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    }
  }

  async function remove() {
    if (!issue || !confirmDelete()) return;
    try {
      await api.del(`/organizations/${org}/issues/${issue.id}/`);
      toast(`Deleted ${issue.shortId}`);
      void qc.invalidateQueries({ queryKey: ['issues', apiBase] });
      navigate(`${base}/issues`);
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    }
  }

  useHotkeys(
    {
      r: () => issue?.status === 'unresolved' && void change(RESOLVE, REOPEN),
      u: () => issue && issue.status !== 'unresolved' && void change(REOPEN),
      i: () => issue?.status === 'unresolved' && void change(IGNORE_ESCALATING, REOPEN),
      Escape: () => navigate(`${base}/issues`),
    },
    !!issue,
  );

  if (issueQ.isError)
    return (
      <div className="page">
        <Empty title="Could not open this issue" action={<Link className="btn" href={`${base}/issues`}>Back to issues</Link>}>
          {String(issueQ.error instanceof Error ? issueQ.error.message : issueQ.error)}
        </Empty>
      </div>
    );
  if (!issue) return <DetailSkeleton />;

  const title = splitTitle(issue.title, issue.metadata?.type);
  const feedback = feedbackQ.data ?? [];

  return (
    <div className="page detail-page">
      <nav className="crumbs">
        <Link href={`${base}/issues`} className="crumbs-back">
          <ArrowLeft size={14} /> Issues
        </Link>
        <ChevronRight size={13} className="faint" />
        <CopyId text={issue.shortId} />
      </nav>

      <header className={`dhead lvl lvl-${issue.level}`}>
        <div className="dhead-t">
          <div className="dhead-badges">
            <span className="lvl-label">
              <LevelMark level={issue.level} crash={issue.isCrash} />
              {issue.level}
            </span>
            {issue.isCrash && <span className="badge crash">Crash</span>}
            {issue.status === 'unresolved' && issue.substatus === 'regressed' && <span className="badge regressed">Regressed</span>}
            {issue.status === 'unresolved' && issue.substatus === 'new' && <span className="badge new">New</span>}
            {issue.status === 'unresolved' && issue.substatus === 'escalating' && <span className="badge escalating">Escalating</span>}
            <AnimatePresence mode="popLayout">
              {issue.status !== 'unresolved' && (
                <motion.span
                  key={issue.status + JSON.stringify(issue.statusDetails)}
                  className={`badge ${issue.status === 'resolved' ? 'good' : 'outline'}`}
                  initial={{ opacity: 0, scale: 0.8, y: 4 }}
                  animate={{ opacity: 1, scale: 1, y: 0 }}
                  exit={{ opacity: 0, scale: 0.9 }}
                  transition={{ type: 'spring', stiffness: 500, damping: 26 }}
                >
                  {issue.status === 'resolved' && <CheckIcon size={11} strokeWidth={3} />}
                  {statusLabel(issue)}
                </motion.span>
              )}
            </AnimatePresence>
          </div>
          <h1 className="dtitle">{title.type ? shortType(title.type) : title.value}</h1>
          {title.type && title.value && <p className="dvalue">{title.value}</p>}
          {issue.culprit && (
            <p className="dculprit mono" title={issue.culprit}>
              <FileCode2 size={13} />
              {shortCulprit(issue.culprit)}
            </p>
          )}
          <IssueLinks issueId={issue.id} links={issue.annotations ?? []} onChange={() => void qc.invalidateQueries({ queryKey: issueKey })} />
        </div>
        <div className="dactions">
          <PriorityMenu
            current={issue.priority}
            onChange={(p) => void quick({ priority: p }, `Priority set to ${p}`)}
            trigger={
              <button className="btn prio-btn" aria-label="Priority">
                <PriorityMark priority={issue.priority} />
                <span className="cap">{issue.priority}</span>
              </button>
            }
          />
          <AssignMenu
            current={issue.assignedTo}
            onAssign={(v, label) => void quick({ assignedTo: v }, v ? `Assigned to ${label}` : 'Unassigned')}
            trigger={
              <button className="btn assign-btn" aria-label="Assignee">
                {issue.assignedTo ? <span className="assignee sm">{initials(issue.assignedTo.name)}</span> : <span className="assignee sm empty">?</span>}
                <span>{issue.assignedTo ? issue.assignedTo.name : 'Assign'}</span>
              </button>
            }
          />
          <AnimatePresence mode="popLayout" initial={false}>
            {issue.status === 'unresolved' ? (
              <motion.div key="open" className="dactions-row" initial={{ opacity: 0, y: -4 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, y: 4 }}>
                <div className="split">
                  <button className="btn primary split-main" disabled={busy} onClick={() => void change(RESOLVE, REOPEN)}>
                    <CheckIcon size={15} /> Resolve <span className="kbd">r</span>
                  </button>
                  <Menu
                    width={250}
                    trigger={
                      <button className="btn primary split-caret" disabled={busy} aria-label="More ways to resolve">
                        <ChevronDown size={15} />
                      </button>
                    }
                  >
                    <MenuItem hint="r" onSelect={() => void change(RESOLVE, REOPEN)}>
                      Resolve now
                    </MenuItem>
                    <MenuItem onSelect={() => void change(RESOLVE_NEXT, REOPEN)}>In the next release</MenuItem>
                    <MenuItem hint={shortRel(issue.lastRelease?.version)} onSelect={() => void change(RESOLVE_CURRENT, REOPEN)}>
                      In the current release
                    </MenuItem>
                  </Menu>
                </div>
                <Menu
                  width={230}
                  trigger={
                    <button className="btn" disabled={busy}>
                      <EyeOff size={15} /> Ignore <ChevronDown size={14} />
                    </button>
                  }
                >
                  {IGNORE_OPTIONS.map((g, gi) => (
                    <div key={gi}>
                      {gi > 0 && <MenuSep />}
                      {g.group && <MenuLabel>{g.group}</MenuLabel>}
                      {g.items.map((it) => (
                        <MenuItem key={it.label} hint={it.hint} onSelect={() => void change(it.change, REOPEN)}>
                          {it.label}
                        </MenuItem>
                      ))}
                    </div>
                  ))}
                </Menu>
              </motion.div>
            ) : (
              <motion.div key="closed" className="dactions-row" initial={{ opacity: 0, y: -4 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, y: 4 }}>
                <button className="btn" disabled={busy} onClick={() => void change(REOPEN)}>
                  <RotateCcw size={14} /> Reopen <span className="kbd">u</span>
                </button>
              </motion.div>
            )}
          </AnimatePresence>
          <IssueMore issue={issue} onDelete={remove} />
        </div>
      </header>

      <Facts issue={issue} />

      <div className="dtabs">
        {[
          { k: 'details', label: 'Details', href: `${base}/issues/${issue.id}${location.search}` },
          { k: 'events', label: 'Events', count: Number(issue.count), href: `${base}/issues/${issue.id}/events` },
          { k: 'feedback', label: 'Feedback', count: feedback.length, href: `${base}/issues/${issue.id}/feedback` },
          { k: 'activity', label: 'Activity', count: issue.numComments ?? 0, href: `${base}/issues/${issue.id}/activity` },
          ...((hashesQ.data?.length ?? 0) > 1 || tab === 'merged'
            ? [{ k: 'merged', label: 'Merged', count: hashesQ.data?.length ?? 0, href: `${base}/issues/${issue.id}/merged` }]
            : []),
        ].map((t) => (
          <Link key={t.k} href={t.href} replace className={`dtab ${tab === t.k ? 'on' : ''}`}>
            {t.label}
            {t.count ? <span className="dtab-n num">{compact(t.count)}</span> : null}
            {tab === t.k && <motion.span layoutId="dtab-ind" className="dtab-ind" transition={{ type: 'spring', stiffness: 520, damping: 40 }} />}
          </Link>
        ))}
      </div>

      {tab === 'events' ? (
        <IssueEvents issue={issue} />
      ) : tab === 'feedback' ? (
        <FeedbackList items={feedback} issue={issue} />
      ) : tab === 'activity' ? (
        <ActivityTab issueId={issue.id} activity={issue.activity ?? []} />
      ) : tab === 'merged' ? (
        <MergedHashes issueId={issue.id} />
      ) : (
        <div className="dlayout">
          <div className="dmain">
            <EventView issue={issue} feedback={feedback} />
          </div>
          <Aside issue={issue} />
        </div>
      )}
    </div>
  );
}

function confirmDelete() {
  return window.confirm('Delete this issue and all its events? This cannot be undone.');
}

function statusLabel(issue: Issue): string {
  if (issue.status === 'resolved') {
    const d = issue.statusDetails as Record<string, unknown>;
    if (d?.inNextRelease) return 'Resolved in next release';
    if (d?.inRelease) return `Resolved in ${shortRel(String(d.inRelease))}`;
    return 'Resolved';
  }
  if (issue.status === 'ignored') {
    if (issue.substatus === 'archived_forever') return 'Ignored forever';
    if (issue.substatus === 'archived_until_escalating') return 'Ignored until it escalates';
    return 'Ignored';
  }
  return '';
}

function CopyId({ text }: { text: string }) {
  const [copied, copy] = useCopy();
  return (
    <Tip label={copied ? 'Copied' : 'Copy issue id'}>
      <button className="crumbs-id mono" onClick={() => copy(text)}>
        {text}
        {copied ? <CheckIcon size={12} /> : <Copy size={12} />}
      </button>
    </Tip>
  );
}

function IssueMore({ issue, onDelete }: { issue: Issue; onDelete: () => void }) {
  const me = useMe();
  const [, copy] = useCopy();
  return (
    <Menu
      width={210}
      trigger={
        <button className="btn icon" aria-label="More">
          <svg width="16" height="16" viewBox="0 0 16 16" fill="currentColor">
            <circle cx="3.5" cy="8" r="1.3" />
            <circle cx="8" cy="8" r="1.3" />
            <circle cx="12.5" cy="8" r="1.3" />
          </svg>
        </button>
      }
    >
      <MenuItem icon={<Link2 size={15} />} onSelect={() => (copy(location.origin + location.pathname), toast('Link copied'))}>
        Copy link
      </MenuItem>
      <MenuItem icon={<Copy size={15} />} onSelect={() => (copy(issue.shortId), toast('Issue id copied'))}>
        Copy issue id
      </MenuItem>
      {me.user.isAdmin && (
        <>
          <MenuSep />
          <MenuItem icon={<Trash2 size={15} />} onSelect={onDelete}>
            <span style={{ color: 'var(--crash-ink)' }}>Delete issue</span>
          </MenuItem>
        </>
      )}
    </Menu>
  );
}

// ---- Facts and trend ---------------------------------------------------------------------------

function Facts({ issue }: { issue: Issue }) {
  const [range, setRange] = useState<'24h' | '30d'>('30d');
  const points = issue.stats?.[range] ?? [];
  const now = useNow(30_000);
  return (
    <section className="facts card">
      <div className="fact">
        <div className="eyebrow">Events</div>
        <div className="fact-big">
          <Ticker value={Number(issue.count)} />
        </div>
      </div>
      <div className="fact">
        <div className="eyebrow">Players</div>
        <div className="fact-big">
          <Ticker value={issue.userCount} />
        </div>
      </div>
      <div className="fact">
        <div className="eyebrow">First seen</div>
        <div className="fact-when" title={dateTime(issue.firstSeen)}>
          {ago(issue.firstSeen, now)}
        </div>
        <div className="fact-sub">{issue.firstRelease ? <>in <span className="mono">{shortRel(issue.firstRelease.version)}</span></> : dateTime(issue.firstSeen)}</div>
      </div>
      <div className="fact">
        <div className="eyebrow">Last seen</div>
        <div className="fact-when" title={dateTime(issue.lastSeen)}>
          {ago(issue.lastSeen, now)}
        </div>
        <div className="fact-sub">{issue.lastRelease ? <>in <span className="mono">{shortRel(issue.lastRelease.version)}</span></> : dateTime(issue.lastSeen)}</div>
      </div>
      <div className="fact fact-chart">
        <div className="fact-chart-head">
          <span className="eyebrow">{range === '24h' ? 'Last 24 hours' : 'Last 30 days'}</span>
          <span className="mini-tabs">
            {(['24h', '30d'] as const).map((r) => (
              <button key={r} className={range === r ? 'on' : ''} onClick={() => setRange(r)}>
                {r}
              </button>
            ))}
          </span>
        </div>
        <TimeChart key={range} height={74} bucket={range === '24h' ? 3600 : 86400} series={[{ key: 'events', label: 'Events', color: issue.isCrash ? 'var(--crash)' : 'var(--bar)', points }]} />
      </div>
    </section>
  );
}

// ---- One event -----------------------------------------------------------------------------------

function EventView({ issue, feedback }: { issue: Issue; feedback: Feedback[] }) {
  const { org, slug, base } = useProject();
  const { query } = useLocation();
  const which = query.get('event') ?? 'latest';
  const me = useMe();
  const [allFrames, setAllFrames] = useState(false);
  const [viewing, setViewing] = useState<AttachmentRef | null>(null);
  const eventQ = useQuery({
    queryKey: ['event', org, issue.id, which],
    queryFn: () => api.get<Event>(`/organizations/${org}/issues/${issue.id}/events/${which}/`),
    placeholderData: (prev) => prev,
  });
  const event = eventQ.data;

  useHotkeys({
    '[': () => event?.previousEventID && setQuery({ event: event.previousEventID }, { replace: false }),
    ']': () => event?.nextEventID && setQuery({ event: event.nextEventID }, { replace: false }),
  });

  const entry = (t: string) => event?.entries.find((e) => e.type === t)?.data;
  const exceptions: ExceptionValue[] = entry('exception')?.values ?? [];
  const threads: Thread[] = entry('threads')?.values ?? [];
  const otherThreads = threads.filter((t) => t.stacktrace?.frames?.length);
  const message = entry('message');
  const crumbs: Breadcrumb[] = entry('breadcrumbs')?.values ?? [];
  const images: DebugImage[] = entry('debugmeta')?.images ?? [];
  const messageStack = !exceptions.length && otherThreads.length === 1 ? otherThreads[0] : null;
  const title = splitTitle(issue.title, issue.metadata?.type);

  if (eventQ.isLoading) return <Loading />;
  if (!event)
    return (
      <Empty title="No event stored" icon={<Paperclip size={18} />}>
        Its events may have expired under the retention settings.
      </Empty>
    );

  return (
    <motion.div key={event.eventID} initial={{ opacity: 0.4 }} animate={{ opacity: 1 }} transition={{ duration: 0.25 }} className="event">
      <div className="evbar">
        <div className="evbar-info">
          <span className="eyebrow">Event</span>
          <span className="mono evbar-id" title={event.eventID}>
            {event.eventID.slice(0, 8)}
          </span>
          <span className="faint">{dateTime(event.dateCreated)}</span>
          {event.release && <span className="chip mono">{shortRel(event.release.version)}</span>}
          {event.environment && <span className="chip">{event.environment}</span>}
          {event.user?.id ? (
            <Tip label={`Player ${String(event.user.id)}`}>
              <span className="chip">
                <UserIcon size={11} /> {String(event.user.id).slice(0, 8)}
              </span>
            </Tip>
          ) : null}
        </div>
        <div className="evbar-nav">
          <Tip label="Oldest event">
            <button className="btn sm icon ghost" onClick={() => setQuery({ event: 'oldest' }, { replace: false })} aria-label="Oldest event">
              <ChevronsLeft size={15} />
            </button>
          </Tip>
          <Tip label="Older event" kbd="[">
            <button className="btn sm icon" disabled={!event.previousEventID} onClick={() => setQuery({ event: event.previousEventID }, { replace: false })} aria-label="Older event">
              <ChevronLeft size={15} />
            </button>
          </Tip>
          <Tip label="Newer event" kbd="]">
            <button className="btn sm icon" disabled={!event.nextEventID} onClick={() => setQuery({ event: event.nextEventID }, { replace: false })} aria-label="Newer event">
              <ChevronRight size={15} />
            </button>
          </Tip>
          <Tip label="Latest event">
            <button className="btn sm icon ghost" onClick={() => setQuery({ event: null }, { replace: false })} aria-label="Latest event">
              <ChevronsRight size={15} />
            </button>
          </Tip>
        </div>
      </div>

      <SuspectCommits eventId={event.eventID} />

      {event.errors?.length > 0 && (
        <div className="notice">
          {event.errors.map((er, i) => (
            <div key={i}>
              <b>While processing:</b> {er.type.replace(/_/g, ' ')}
              {er.message ? ` · ${er.message}` : ''}
            </div>
          ))}
        </div>
      )}

      {[...exceptions].reverse().map((exc, i) => {
        const value = dropRepeat(exc.type ?? '', exc.value ?? '');
        const showType = !(i === 0 && exc.type === shortType(title.type)) && exc.type;
        return (
          <Section
            key={i}
            title={i === 0 ? 'Exception' : 'Caused by'}
            right={
              i === 0 && exc.stacktrace?.frames?.length ? (
                <label className="switch">
                  <input type="checkbox" checked={allFrames} onChange={(e) => setAllFrames(e.target.checked)} />
                  <span className="switch-track" />
                  All frames
                </label>
              ) : null
            }
          >
            {(showType || value || exc.mechanism?.type) && (
              <div className="exc">
                <div className="exc-head">
                  {showType && <span className="mono exc-type">{exc.type}</span>}
                  {exc.mechanism?.type && <span className="badge outline">{exc.mechanism.type}</span>}
                  {exc.mechanism?.handled === false && <span className="badge crash">unhandled</span>}
                  {exc.mechanism?.handled === true && <span className="badge outline">handled</span>}
                </div>
                {value && <p className="exc-value">{value}</p>}
              </div>
            )}
            {exc.stacktrace?.frames?.length ? <StackTrace key={event.eventID + i} frames={exc.stacktrace.frames} expandAll={allFrames} crashed={i === 0} /> : null}
          </Section>
        );
      })}

      {message && !exceptions.length && (
        <Section title="Message">
          <pre className="message">{message.formatted ?? message.message}</pre>
        </Section>
      )}

      {messageStack?.stacktrace && (
        <Section
          title="Stack trace"
          right={
            <label className="switch">
              <input type="checkbox" checked={allFrames} onChange={(e) => setAllFrames(e.target.checked)} />
              <span className="switch-track" />
              All frames
            </label>
          }
        >
          <StackTrace key={event.eventID} frames={messageStack.stacktrace.frames} expandAll={allFrames} crashed={false} />
        </Section>
      )}

      {otherThreads.length > 0 && !messageStack && <Threads threads={otherThreads} eventId={event.eventID} />}

      {crumbs.length > 0 && <Breadcrumbs crumbs={crumbs} eventTime={event.dateCreated} />}

      <Contexts event={event} />

      <ExtraData extra={event.extra} />

      {event.tags.length > 0 && (
        <Section title="Tags" right={<span className="faint">click one to filter issues</span>}>
          <div className="tags">
            {event.tags.map((t) => (
              <Link key={t.key} className="tag" href={`${base}/issues?tab=all&query=${encodeURIComponent(`${t.key}:"${t.value}"`)}`}>
                <span className="tag-k">{t.key}</span>
                <span className="tag-v">{t.value}</span>
              </Link>
            ))}
          </div>
        </Section>
      )}

      {images.length > 0 && <Images images={images} />}

      {event.attachments.length > 0 && (
        <Section title="Attachments" count={event.attachments.length}>
          <ul className="atts card">
            {event.attachments.map((a) => (
              <li key={a.id}>
                <span className="att-ic">
                  <Paperclip size={15} />
                </span>
                <span className="att-name mono">{a.name}</span>
                <span className="faint">{a.type.replace('event.', '')}</span>
                <span className="faint num">{bytes(a.size)}</span>
                {a.type !== 'event.minidump' || me.user.isAdmin ? (
                  <span className="att-acts">
                    {attachmentKind(a) !== 'binary' && (
                      <button className="btn sm" onClick={() => setViewing(a)}>
                        <Eye size={14} /> View
                      </button>
                    )}
                    <a className="btn sm ghost" href={`/api/0/projects/${org}/${slug}/events/${event.eventID}/attachments/${a.id}/`} download>
                      <Download size={14} />
                    </a>
                  </span>
                ) : (
                  <Tip label="Minidumps hold pieces of a player's memory">
                    <span className="faint att-lock">
                      <Lock size={13} /> admins only
                    </span>
                  </Tip>
                )}
              </li>
            ))}
          </ul>
        </Section>
      )}

      <AttachmentViewer
        attachment={viewing}
        url={viewing ? `/api/0/projects/${org}/${slug}/events/${event.eventID}/attachments/${viewing.id}/` : ''}
        onClose={() => setViewing(null)}
      />

      {feedback.length > 0 && (
        <Section title="Player feedback" count={feedback.length}>
          <FeedbackCards items={feedback.slice(0, 3)} issue={issue} />
        </Section>
      )}

      <div className="ev-sdk faint">
        {event.sdk?.name && (
          <>
            Sent by <span className="mono">{event.sdk.name}</span> {event.sdk.version}
          </>
        )}
        {event.platform && <> · platform {event.platform}</>}
        <> · received {dateTime(event.dateReceived)}</>
      </div>
    </motion.div>
  );
}

function Section({ title, count, right, children }: { title: string; count?: number; right?: ReactNode; children: ReactNode }) {
  return (
    <section className="dsec">
      <h2 className="section-title">
        {title}
        {count !== undefined && <span className="count">{count}</span>}
        {right && <span className="right">{right}</span>}
      </h2>
      {children}
    </section>
  );
}

function Threads({ threads, eventId }: { threads: Thread[]; eventId: string }) {
  const [open, setOpen] = useState(false);
  const [one, setOne] = useState<number | null>(null);
  return (
    <section className="dsec">
      <button className="section-title fold" onClick={() => setOpen((o) => !o)} aria-expanded={open}>
        <motion.span animate={{ rotate: open ? 90 : 0 }} className="fold-chev">
          <ChevronRight size={14} />
        </motion.span>
        Other threads <span className="count">{threads.length}</span>
      </button>
      <AnimatePresence initial={false}>
        {open && (
          <motion.div className="threads card" initial={{ height: 0, opacity: 0 }} animate={{ height: 'auto', opacity: 1 }} exit={{ height: 0, opacity: 0 }} transition={{ duration: 0.25, ease: [0.22, 1, 0.36, 1] }}>
            {threads.map((t) => (
              <div key={t.id} className={`thread ${one === t.id ? 'open' : ''}`}>
                <button className="thread-h" onClick={() => setOne(one === t.id ? null : t.id)}>
                  <motion.span animate={{ rotate: one === t.id ? 90 : 0 }} className="fold-chev">
                    <ChevronRight size={13} />
                  </motion.span>
                  <span className="mono faint">#{t.id}</span>
                  <span className="thread-name">{t.name ?? 'unnamed thread'}</span>
                  {t.crashed && <span className="badge crash">crashed</span>}
                  <span className="faint thread-n">{t.stacktrace?.frames.length} frames</span>
                </button>
                <AnimatePresence initial={false}>
                  {one === t.id && (
                    <motion.div className="thread-body" initial={{ height: 0, opacity: 0 }} animate={{ height: 'auto', opacity: 1 }} exit={{ height: 0, opacity: 0 }} transition={{ duration: 0.22 }}>
                      <StackTrace key={eventId + t.id} frames={t.stacktrace?.frames ?? []} crashed={!!t.crashed} />
                    </motion.div>
                  )}
                </AnimatePresence>
              </div>
            ))}
          </motion.div>
        )}
      </AnimatePresence>
    </section>
  );
}

// ---- Breadcrumbs -------------------------------------------------------------------------------

function crumbMs(t: string | number | undefined): number | null {
  if (t === undefined) return null;
  const v = typeof t === 'number' ? t * 1000 : Date.parse(t);
  return Number.isNaN(v) ? null : v;
}
function crumbText(c: Breadcrumb): string {
  if (c.message) return c.message;
  if (!c.data) return '';
  return Object.entries(c.data)
    .map(([k, v]) => `${k}=${typeof v === 'object' ? JSON.stringify(v) : v}`)
    .join('  ');
}
function relative(ms: number, at: number): string {
  const d = (ms - at) / 1000;
  if (Math.abs(d) < 0.05) return '0s';
  const a = Math.abs(d);
  const s = a < 60 ? `${a.toFixed(a < 10 ? 1 : 0)}s` : a < 3600 ? `${Math.floor(a / 60)}m ${Math.round(a % 60)}s` : `${Math.floor(a / 3600)}h ${Math.round((a % 3600) / 60)}m`;
  return d < 0 ? `−${s}` : `+${s}`;
}

function Breadcrumbs({ crumbs, eventTime }: { crumbs: Breadcrumb[]; eventTime: string }) {
  const [all, setAll] = useState(false);
  const [filter, setFilter] = useState('');
  const at = Date.parse(eventTime);
  const filtered = useMemo(() => {
    const f = filter.trim().toLowerCase();
    if (!f) return crumbs;
    return crumbs.filter((c) => `${c.category ?? ''} ${c.type ?? ''} ${c.level ?? ''} ${crumbText(c)}`.toLowerCase().includes(f));
  }, [crumbs, filter]);
  const shown = all || filter ? filtered : filtered.slice(-12);
  return (
    <Section
      title="Breadcrumbs"
      count={crumbs.length}
      right={
        <span className="crumb-filter">
          <Search size={13} />
          <input value={filter} onChange={(e) => setFilter(e.target.value)} placeholder="Filter" spellCheck={false} />
        </span>
      }
    >
      <ol className="timeline card">
        {filtered.length > shown.length && (
          <li className="tl-more">
            <button onClick={() => setAll(true)}>Show {filtered.length - shown.length} earlier</button>
          </li>
        )}
        {shown.length === 0 && <li className="tl-none faint">No breadcrumb matches “{filter}”</li>}
        {shown.map((c, i) => {
          const ms = crumbMs(c.timestamp);
          const bad = c.level === 'error' || c.level === 'fatal';
          return (
            <li key={i} className={`tl ${bad ? 'bad' : ''} ${c.level === 'warning' ? 'warn' : ''}`}>
              <span className="tl-rail">
                <span className="tl-node" />
              </span>
              <span className="tl-cat">{c.category ?? c.type ?? 'default'}</span>
              <span className="tl-msg">{crumbText(c)}</span>
              <span className="tl-time">
                {ms !== null && (
                  <Tip label={new Date(ms).toLocaleString(undefined, { hour12: false })}>
                    <span className="num">{relative(ms, at)}</span>
                  </Tip>
                )}
              </span>
            </li>
          );
        })}
        <li className="tl tl-event">
          <span className="tl-rail">
            <span className="tl-node" />
          </span>
          <span className="tl-cat">event</span>
          <span className="tl-msg">This event</span>
          <span className="tl-time num">0s</span>
        </li>
      </ol>
    </Section>
  );
}

// ---- Contexts ----------------------------------------------------------------------------------

const CONTEXT_ORDER = ['device', 'os', 'gpu', 'app', 'unity', 'runtime'];
const CONTEXT_META: Record<string, { label: string; icon: ReactNode }> = {
  device: { label: 'Device', icon: <Monitor size={14} /> },
  os: { label: 'Operating system', icon: <AppWindow size={14} /> },
  gpu: { label: 'GPU', icon: <Cpu size={14} /> },
  app: { label: 'App', icon: <Gamepad2 size={14} /> },
  unity: { label: 'Unity', icon: <Box size={14} /> },
  runtime: { label: 'Runtime', icon: <Code2 size={14} /> },
  user: { label: 'Player', icon: <UserIcon size={14} /> },
};

// Byte sizes and timestamps read better formatted, as Sentry shows them.
export function contextValue(ctx: string, k: string, v: unknown): string {
  // GPU memory is reported in megabytes (sentry-dotnet src/Sentry/Protocol/Gpu.cs), the others in bytes.
  if (ctx === 'gpu' && k === 'memory_size' && typeof v === 'number') return bytes(v * 1024 * 1024);
  if (typeof v === 'number' && /(memory|storage|size)$/.test(k) && !/texture|count/.test(k) && v > 4096) return bytes(v);
  if (typeof v === 'string' && /(_time|_start_time)$/.test(k) && !Number.isNaN(Date.parse(v))) return dateTime(v);
  if (typeof v === 'boolean') return v ? 'yes' : 'no';
  return String(v);
}

function Contexts({ event }: { event: Event }) {
  const c: Record<string, Record<string, unknown>> = { ...(event.contexts ?? {}) };
  if (event.user && Object.keys(event.user).length) c.user = event.user as Record<string, unknown>;
  const keys = [...CONTEXT_ORDER.filter((k) => c[k]), ...Object.keys(c).filter((k) => !CONTEXT_ORDER.includes(k) && !['trace', 'feedback'].includes(k))];
  const cards = keys
    .map((k) => ({ key: k, values: Object.entries(c[k] ?? {}).filter(([kk, v]) => kk !== 'type' && v !== null && v !== '' && typeof v !== 'object') }))
    .filter((x) => x.values.length);
  if (!cards.length) return null;
  return (
    <Section title="Context">
      <div className="ctx">
        {cards.map((card) => {
          const meta = CONTEXT_META[card.key];
          return (
            <div key={card.key} className="ctx-card card">
              <div className="ctx-name">
                <span className="ctx-ic">{meta?.icon ?? <Box size={14} />}</span>
                {meta?.label ?? card.key}
              </div>
              <dl>
                {card.values.slice(0, 14).map(([k, v]) => (
                  <div key={k} className="ctx-row">
                    <dt>{k.replace(/_/g, ' ')}</dt>
                    <dd title={String(v)}>{contextValue(card.key, k, v)}</dd>
                  </div>
                ))}
              </dl>
            </div>
          );
        })}
      </div>
    </Section>
  );
}

// ---- The game's own data (`extra`) -------------------------------------------------------------

/** A value as the SDK sent it; JSON objects in strings (SetExtra with serialized data) are opened. */
function parseExtra(v: unknown): Record<string, unknown> | unknown[] | null {
  if (v && typeof v === 'object') return v as Record<string, unknown>;
  if (typeof v === 'string' && /^[[{]/.test(v.trim())) {
    try {
      const p = JSON.parse(v);
      return p && typeof p === 'object' ? p : null;
    } catch {
      return null;
    }
  }
  return null;
}

function show(v: unknown): string {
  if (v === null || v === undefined) return '—';
  if (typeof v === 'number') return Number.isInteger(v) ? String(v) : String(Math.round(v * 100) / 100);
  if (typeof v === 'object') return JSON.stringify(v);
  return String(v);
}

function ExtraData({ extra }: { extra?: Record<string, unknown> }) {
  const entries = Object.entries(extra ?? {});
  if (!entries.length) return null;
  const structured = entries.map(([k, v]) => ({ k, v, obj: parseExtra(v) }));
  const plain = structured.filter((x) => !x.obj || Array.isArray(x.obj));
  const objects = structured.filter((x) => x.obj && !Array.isArray(x.obj));
  return (
    <Section title="Additional data" right={<span className="faint">sent by the game</span>}>
      <div className="ctx">
        {objects.map(({ k, obj }) => (
          <div key={k} className="ctx-card card">
            <div className="ctx-name">
              <span className="ctx-ic">
                <Code2 size={14} />
              </span>
              {k}
            </div>
            <dl>
              {Object.entries(obj as Record<string, unknown>).slice(0, 20).map(([kk, vv]) => (
                <div key={kk} className="ctx-row">
                  <dt>{kk.replace(/_/g, ' ')}</dt>
                  <dd title={show(vv)}>{show(vv)}</dd>
                </div>
              ))}
            </dl>
          </div>
        ))}
        {plain.length > 0 && (
          <div className="ctx-card card">
            <div className="ctx-name">
              <span className="ctx-ic">
                <Code2 size={14} />
              </span>
              Other
            </div>
            <dl>
              {plain.map(({ k, v }) => (
                <div key={k} className="ctx-row">
                  <dt>{k}</dt>
                  <dd title={show(v)}>{show(v)}</dd>
                </div>
              ))}
            </dl>
          </div>
        )}
      </div>
    </Section>
  );
}

// ---- Loaded images (native crashes) ------------------------------------------------------------

interface DebugImage {
  code_file?: string;
  debug_file?: string;
  debug_id?: string;
  debug_status?: string;
  unwind_status?: string;
  arch?: string;
  image_addr?: string;
}

function Images({ images }: { images: DebugImage[] }) {
  const [all, setAll] = useState(false);
  // Images no frame touched say nothing about this crash; they stay folded.
  const used = images.filter((i) => i.debug_status && i.debug_status !== 'unused');
  const list = all ? images : used;
  const missing = used.filter((i) => i.debug_status === 'missing').length;
  return (
    <Section
      title="Loaded images"
      count={images.length}
      right={
        <span>
          {missing > 0 ? <span className="health-warn">{missing} without symbols</span> : used.length > 0 ? 'symbols found for every image in the stack' : ''}
        </span>
      }
    >
      <div className="images card">
        {list.map((im, i) => (
          <div key={i} className="img-row">
            <span className={`img-dot s-${im.debug_status}`} />
            <span className="mono img-name" title={im.code_file}>
              {(im.code_file ?? im.debug_file ?? '?').split(/[\\/]/).pop()}
            </span>
            <span className="mono faint img-addr">{im.image_addr}</span>
            <span className="img-status">{(im.debug_status ?? '').replace(/_/g, ' ')}</span>
          </div>
        ))}
        {images.length > used.length && (
          <button className="img-more" onClick={() => setAll((a) => !a)}>
            {all ? 'Only images in the stack' : `Show all ${images.length} images`}
          </button>
        )}
      </div>
    </Section>
  );
}

// ---- Sidebar -------------------------------------------------------------------------------------

const HIDDEN_TAGS = ['level', 'user', 'mechanism', 'handled'];
const activityLabel = (t: string) =>
  (
    {
      set_resolved: 'Resolved',
      set_unresolved: 'Reopened',
      set_ignored: 'Ignored',
      set_regression: 'Regressed',
      first_seen: 'First seen',
      merge: 'Merged',
      set_resolved_in_release: 'Resolved in release',
      set_escalating: 'Escalating',
    } as Record<string, string>
  )[t] ?? t.replace(/^set_/, '').replace(/_/g, ' ');

function Aside({ issue }: { issue: Issue }) {
  const { base } = useProject();
  const tags = (issue.tags ?? []).filter((t) => !HIDDEN_TAGS.includes(t.key));
  return (
    <aside className="daside">
      {tags.length > 0 && (
        <div className="abox">
          <h3 className="eyebrow">Where it happens</h3>
          {tags.map((t) => (
            <div key={t.key} className="dist">
              <div className="dist-k">
                {t.key}
                {t.uniqueValues > 1 && <span className="faint"> · {t.uniqueValues}</span>}
              </div>
              {t.topValues.slice(0, 3).map((v) => {
                const pct = Math.round((v.count / Math.max(1, t.totalValues)) * 100);
                return (
                  <Link key={v.value} className="dist-row" href={`${base}/issues?tab=all&query=${encodeURIComponent(`${t.key}:"${v.value}"`)}`} title={`${v.value}: ${v.count}`}>
                    <span className="dist-v">{v.value}</span>
                    <span className="dist-p num">{pct}%</span>
                    <span className="dist-track">
                      <motion.span className="dist-fill" initial={{ width: 0 }} animate={{ width: `${pct}%` }} transition={{ duration: 0.6, ease: [0.22, 1, 0.36, 1] }} />
                    </span>
                  </Link>
                );
              })}
            </div>
          ))}
        </div>
      )}
      {issue.activity && issue.activity.length > 0 && (
        <div className="abox">
          <h3 className="eyebrow">Activity</h3>
          <ol className="act">
            {issue.activity.slice(0, 10).map((a) => (
              <li key={a.id} className={`act-${a.type}`}>
                <span className="act-dot" />
                <span className="act-name">
                  {activityLabel(a.type)}
                  {a.user && <span className="faint"> · {a.user.name || a.user.email}</span>}
                </span>
                <span className="faint act-when">{ago(a.dateCreated)}</span>
              </li>
            ))}
          </ol>
        </div>
      )}
      {issue.grouping && (
        <details className="abox grouping">
          <summary className="eyebrow">
            Why these events are grouped <ChevronDown size={12} />
          </summary>
          <p className="faint small">Strategy: {issue.grouping.variant}</p>
          {issue.grouping.rule && (
            <p className="small">
              By the project’s fingerprint rule <code>{issue.grouping.rule}</code>
            </p>
          )}
          <ul className="mono">
            {issue.grouping.components.slice(0, 24).map((c, i) => (
              <li key={i}>{c}</li>
            ))}
          </ul>
        </details>
      )}
      <div className="akeys">
        <span>
          <span className="kbd">r</span> resolve
        </span>
        <span>
          <span className="kbd">i</span> ignore
        </span>
        <span>
          <span className="kbd">[</span>
          <span className="kbd">]</span> events
        </span>
        <span>
          <span className="kbd">esc</span> back
        </span>
      </div>
    </aside>
  );
}

// ---- Events tab -------------------------------------------------------------------------------

function IssueEvents({ issue }: { issue: Issue }) {
  const { org, base } = useProject();
  const [cursor, setCursor] = useState<string | null>(null);
  const q = useQuery({
    queryKey: ['issue-events', org, issue.id, cursor],
    queryFn: () => api.page<EventSummary>(`/organizations/${org}/issues/${issue.id}/events/?limit=50${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ''}`),
    placeholderData: (p) => p,
  });
  const now = useNow();
  if (q.isLoading) return <Loading />;
  const items = q.data?.items ?? [];
  if (!items.length) return <Empty title="No events stored">They may have expired under the retention settings.</Empty>;
  const tag = (e: EventSummary, k: string) => e.tags?.find((t) => t.key === k)?.value;
  return (
    <div className="etable card">
      <div className="erow ehead">
        <span>Event</span>
        <span>When</span>
        <span>Release</span>
        <span>Environment</span>
        <span>OS</span>
        <span>Device</span>
      </div>
      {items.map((e) => (
        <Link key={e.eventID} className="erow" href={`${base}/issues/${issue.id}?event=${e.eventID}`}>
          <span className="mono">{e.eventID.slice(0, 8)}</span>
          <span title={dateTime(e.dateCreated)}>{ago(e.dateCreated, now)}</span>
          <span className="mono">{shortRel(e.release) || '—'}</span>
          <span>{e.environment ?? '—'}</span>
          <span className="ellipsis">{tag(e, 'os') ?? '—'}</span>
          <span className="ellipsis">{tag(e, 'device') ?? tag(e, 'gpu.name') ?? '—'}</span>
        </Link>
      ))}
      {(q.data?.next || cursor) && (
        <div className="epager">
          <button className="btn sm" disabled={!cursor} onClick={() => setCursor(null)}>
            Newest
          </button>
          <button className="btn sm" disabled={!q.data?.next} onClick={() => setCursor(q.data?.next ?? null)}>
            Older
          </button>
        </div>
      )}
    </div>
  );
}

// ---- Feedback ---------------------------------------------------------------------------------

function FeedbackList({ items, issue }: { items: Feedback[]; issue: Issue }) {
  if (!items.length) return <Empty title="No player feedback">When a player sends a report through the SDK’s feedback form, it shows up here, linked to its event.</Empty>;
  return <FeedbackCards items={items} issue={issue} />;
}

export function FeedbackCards({ items, issue }: { items: Feedback[]; issue?: Issue }) {
  const { base } = useProject();
  return (
    <div className="fb-list">
      {items.map((f) => (
        <blockquote key={f.id} className="fb card">
          <p>“{f.comments}”</p>
          <footer>
            <span className="avatar sm">{(f.name ?? 'A').slice(0, 1).toUpperCase()}</span>
            <span className="fb-who">{f.name ?? 'Anonymous'}</span>
            {f.email && <span className="faint">{f.email}</span>}
            <span className="faint">· {ago(f.dateCreated)}</span>
            {f.eventID && (issue || f.issue) && (
              <Link className="link fb-ev" href={`${base}/issues/${issue?.id ?? f.issue?.id}?event=${f.eventID}`}>
                Open event
              </Link>
            )}
          </footer>
        </blockquote>
      ))}
    </div>
  );
}

function DetailSkeleton() {
  return (
    <div className="page detail-page">
      <Skeleton w={140} h={14} />
      <div style={{ display: 'grid', gap: 12, marginTop: 26 }}>
        <Skeleton w={90} h={18} />
        <Skeleton w="44%" h={30} />
        <Skeleton w="62%" h={16} />
      </div>
      <div style={{ marginTop: 26 }}>
        <Skeleton h={98} r={12} />
      </div>
      <div style={{ marginTop: 26, display: 'grid', gap: 10 }}>
        {Array.from({ length: 6 }, (_, i) => (
          <Skeleton key={i} h={34} />
        ))}
      </div>
    </div>
  );
}
