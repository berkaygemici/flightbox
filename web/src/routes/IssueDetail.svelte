<script lang="ts">
  import { fade, slide } from 'svelte/transition';
  import { api, type Breadcrumb, type Event, type ExceptionValue, type Feedback, type Issue, type Project, type Thread } from '../lib/api';
  import { ago, bytes, compact, dateTime, shortCulprit, shortType, splitTitle } from '../lib/format';
  import { link, router } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';
  import Sparkline from '../lib/Sparkline.svelte';
  import StackTrace from '../lib/StackTrace.svelte';

  let { project, issueId }: { project: Project; issueId: string } = $props();
  const org = $derived(project.organization.slug);
  const base = $derived(`/${org}/${project.slug}`);
  const eventParam = $derived(router.query.get('event') ?? 'latest');

  let issue = $state<Issue | null>(null);
  let event = $state<Event | null>(null);
  let feedback = $state<Feedback[]>([]);
  let error = $state<string | null>(null);
  let busy = $state(false);
  let menu = $state<'resolve' | 'ignore' | null>(null);
  let showAllThreads = $state(false);
  let showAllCrumbs = $state(false);
  let rawFrames = $state(false);

  async function loadIssue() {
    try {
      issue = await api.get<Issue>(`/organizations/${org}/issues/${issueId}/`);
      // A merged issue answers as its parent: follow it in the URL.
      if (issue.id !== issueId) router.go(`${base}/issues/${issue.id}`, { replace: true });
      feedback = await api.get<Feedback[]>(`/organizations/${org}/issues/${issue.id}/user-feedback/`);
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }
  async function loadEvent(which: string) {
    try {
      event = await api.get<Event>(`/organizations/${org}/issues/${issueId}/events/${which}/`);
    } catch (e) {
      event = null;
    }
  }
  $effect(() => {
    void issueId;
    loadIssue();
  });
  $effect(() => {
    void [issueId, eventParam];
    loadEvent(eventParam);
  });

  async function change(body: Record<string, unknown>) {
    busy = true;
    menu = null;
    try {
      issue = { ...(issue as Issue), ...(await api.put<Issue>(`/organizations/${org}/issues/${issueId}/`, body)) };
      await loadIssue();
    } finally {
      busy = false;
    }
  }

  const exceptions = $derived<ExceptionValue[]>(event?.entries.find((e) => e.type === 'exception')?.data.values ?? []);
  const threads = $derived<Thread[]>(event?.entries.find((e) => e.type === 'threads')?.data.values ?? []);
  const otherThreads = $derived(threads.filter((t) => t.stacktrace?.frames?.length));
  const message = $derived(event?.entries.find((e) => e.type === 'message')?.data ?? null);
  const crumbs = $derived<Breadcrumb[]>(event?.entries.find((e) => e.type === 'breadcrumbs')?.data.values ?? []);
  const shownCrumbs = $derived(showAllCrumbs ? crumbs : crumbs.slice(-12));
  // For a message event, the single (current) thread's stack is the stack.
  const messageStack = $derived(!exceptions.length && otherThreads.length === 1 ? otherThreads[0] : null);

  const title = $derived(issue ? splitTitle(issue.title, issue.metadata?.type) : { type: '', value: '' });
  const CONTEXT_ORDER = ['os', 'device', 'gpu', 'runtime', 'app', 'unity'];
  const contexts = $derived.by(() => {
    const c = event?.contexts ?? {};
    const keys = [...CONTEXT_ORDER.filter((k) => c[k]), ...Object.keys(c).filter((k) => !CONTEXT_ORDER.includes(k) && k !== 'trace' && k !== 'feedback')];
    return keys.map((k) => ({ key: k, values: Object.entries(c[k]).filter(([kk, v]) => kk !== 'type' && v !== null && v !== '' && typeof v !== 'object') }));
  });

  function crumbTime(t: string | number | undefined): string {
    if (t === undefined) return '';
    const d = typeof t === 'number' ? new Date(t * 1000) : new Date(t);
    return d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  }

  function onKey(e: KeyboardEvent) {
    const t = e.target as HTMLElement;
    if (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === 'Escape') { if (menu) menu = null; else router.go(`${base}/issues`); }
    else if (e.key === 'r' && issue?.status !== 'resolved') change({ status: 'resolved' });
    else if (e.key === 'u' && issue?.status !== 'unresolved') change({ status: 'unresolved' });
    else if (e.key === 'i' && issue?.status !== 'ignored') change({ status: 'ignored', substatus: 'archived_until_escalating' });
    else if (e.key === '[' && event?.previousEventID) router.setQuery({ event: event.previousEventID }, { replace: false });
    else if (e.key === ']' && event?.nextEventID) router.setQuery({ event: event.nextEventID }, { replace: false });
  }

  const statusLabel = $derived.by(() => {
    if (!issue) return '';
    if (issue.status === 'resolved') {
      const d = issue.statusDetails as Record<string, unknown>;
      if (d.inNextRelease) return 'Resolved in next release';
      if (d.inRelease) return `Resolved in ${String(d.inRelease).split('@').pop()}`;
      return 'Resolved';
    }
    if (issue.status === 'ignored') return 'Ignored';
    return '';
  });
</script>

<svelte:window onkeydown={onKey} onclick={(e) => { if (menu && !(e.target as HTMLElement).closest('.actions')) menu = null; }} />

{#if error}
  <div class="empty">{error} · <a href="{base}/issues" use:link class="lnk">Back to issues</a></div>
{:else if !issue}
  <div class="empty"><div class="spin" style="margin:0 auto"></div></div>
{:else}
  <a class="back faint" href="{base}/issues" use:link>← Issues</a>
  <header class="head level-{issue.level}">
    <div class="titles">
      <div class="badges">
        <span class="short">{issue.shortId}</span>
        {#if issue.isCrash}<span class="badge crash">Crash</span>{/if}
        {#if issue.substatus === 'regressed'}<span class="badge regressed">Regressed</span>{/if}
        {#if issue.substatus === 'new'}<span class="badge new">New</span>{/if}
        {#if issue.substatus === 'escalating'}<span class="badge escalating">Escalating</span>{/if}
        {#if statusLabel}<span class="badge neutral" in:fade>{statusLabel}</span>{/if}
        <span class="lvl">{issue.level}</span>
      </div>
      <h1>{#if title.type}<span class="type">{shortType(title.type)}</span>{/if}<span class="value">{title.value}</span></h1>
      {#if issue.culprit}<div class="culprit mono" title={issue.culprit}>{shortCulprit(issue.culprit)}</div>{/if}
    </div>
    <div class="actions">
      {#if issue.status === 'unresolved'}
        <div class="split">
          <button class="btn primary" disabled={busy} onclick={() => change({ status: 'resolved' })}>Resolve <span class="kbd dark">r</span></button>
          <button class="btn primary caret" disabled={busy} aria-label="More resolve options" onclick={() => (menu = menu === 'resolve' ? null : 'resolve')}>▾</button>
          {#if menu === 'resolve'}
            <div class="menu card" transition:fade={{ duration: 100 }}>
              <button onclick={() => change({ status: 'resolved' })}>Resolve now</button>
              <button onclick={() => change({ status: 'resolvedInNextRelease' })}>In the next release</button>
              <button onclick={() => change({ status: 'resolved', statusDetails: { inRelease: 'latest' } })}>In the current release{issue.lastRelease ? ` (${issue.lastRelease.version.split('@').pop()})` : ''}</button>
            </div>
          {/if}
        </div>
        <div class="split">
          <button class="btn" disabled={busy} onclick={() => (menu = menu === 'ignore' ? null : 'ignore')}>Ignore ▾</button>
          {#if menu === 'ignore'}
            <div class="menu card" transition:fade={{ duration: 100 }}>
              <button onclick={() => change({ status: 'ignored', substatus: 'archived_until_escalating' })}>Until it escalates <span class="kbd">i</span></button>
              <button onclick={() => change({ status: 'ignored', statusDetails: { ignoreDuration: 60 } })}>For 1 hour</button>
              <button onclick={() => change({ status: 'ignored', statusDetails: { ignoreDuration: 1440 } })}>For 24 hours</button>
              <button onclick={() => change({ status: 'ignored', statusDetails: { ignoreDuration: 10080 } })}>For a week</button>
              <button onclick={() => change({ status: 'ignored', statusDetails: { ignoreCount: 100 } })}>Until 100 more events</button>
              <button onclick={() => change({ status: 'ignored', statusDetails: { ignoreUserCount: 10 } })}>Until 10 more players</button>
              <button onclick={() => change({ status: 'ignored', substatus: 'archived_forever' })}>Forever</button>
            </div>
          {/if}
        </div>
      {:else}
        <button class="btn" disabled={busy} onclick={() => change({ status: 'unresolved' })}>Unresolve <span class="kbd">u</span></button>
      {/if}
    </div>
  </header>

  <div class="layout">
    <div class="primary">
      {#if event}
        <div class="evbar card">
          <div class="evinfo">
            <span class="mono faint" title={event.eventID}>{event.eventID.slice(0, 12)}</span>
            <span>{dateTime(event.dateCreated)}</span>
            {#if event.release}<span class="chip">{event.release.version}</span>{/if}
            {#if event.environment}<span class="chip">{event.environment}</span>{/if}
          </div>
          <div class="evnav">
            <button class="btn small" onclick={() => router.setQuery({ event: 'oldest' }, { replace: false })}>Oldest</button>
            <button class="btn small" disabled={!event.previousEventID} onclick={() => router.setQuery({ event: event?.previousEventID }, { replace: false })} title="Older ([)">‹</button>
            <button class="btn small" disabled={!event.nextEventID} onclick={() => router.setQuery({ event: event?.nextEventID }, { replace: false })} title="Newer (])">›</button>
            <button class="btn small" onclick={() => router.setQuery({ event: null }, { replace: false })}>Latest</button>
          </div>
        </div>

        {#if event.errors?.length}
          <div class="notice">
            {#each event.errors as er}<div>Processing: {er.type.replace(/_/g, ' ')}{er.message ? ` — ${er.message}` : ''}</div>{/each}
          </div>
        {/if}

        {#each [...exceptions].reverse() as exc, i}
          <section class="block">
            <div class="exc-head">
              <h2><span class="type">{exc.type ?? 'Error'}</span></h2>
              {#if exc.mechanism?.type}<span class="badge neutral">{exc.mechanism.type}{exc.mechanism.handled === false ? ' · unhandled' : ''}</span>{/if}
              {#if i === 0}<label class="raw faint"><input type="checkbox" bind:checked={rawFrames} /> all frames</label>{/if}
            </div>
            {#if exc.value}<p class="exc-value">{exc.value}</p>{/if}
            {#if exc.stacktrace?.frames?.length}
              <StackTrace frames={exc.stacktrace.frames} platform={event.platform} expandAll={rawFrames} />
            {/if}
          </section>
        {/each}

        {#if message && !exceptions.length}
          <section class="block">
            <h2 class="sec">Message</h2>
            <pre class="message mono">{message.formatted ?? message.message}</pre>
          </section>
        {/if}
        {#if messageStack?.stacktrace}
          <section class="block">
            <h2 class="sec">Stack trace</h2>
            <StackTrace frames={messageStack.stacktrace.frames} platform={event.platform} expandAll={rawFrames} />
          </section>
        {/if}

        {#if otherThreads.length && !messageStack}
          <section class="block">
            <button class="sec-toggle" onclick={() => (showAllThreads = !showAllThreads)}>
              <h2 class="sec">Other threads</h2><span class="faint">{otherThreads.length} · {showAllThreads ? 'hide' : 'show'}</span>
            </button>
            {#if showAllThreads}
              <div transition:slide={{ duration: 180 }}>
                {#each otherThreads as t (t.id)}
                  <details class="thread">
                    <summary><span class="mono">#{t.id}</span> {t.name ?? ''} <span class="faint">{t.stacktrace?.frames.length} frames</span></summary>
                    <StackTrace frames={t.stacktrace?.frames ?? []} platform={event.platform} />
                  </details>
                {/each}
              </div>
            {/if}
          </section>
        {/if}

        {#if crumbs.length}
          <section class="block">
            <div class="sec-row"><h2 class="sec">Breadcrumbs</h2><span class="faint">{crumbs.length}</span></div>
            <ol class="crumbs card">
              {#if crumbs.length > shownCrumbs.length}
                <li class="more"><button onclick={() => (showAllCrumbs = true)}>Show {crumbs.length - shownCrumbs.length} earlier</button></li>
              {/if}
              {#each shownCrumbs as c, i}
                <li class="crumb lvl-{c.level ?? 'info'}" class:last={i === shownCrumbs.length - 1}>
                  <span class="dot"></span>
                  <span class="cat">{c.category ?? c.type ?? 'default'}</span>
                  <span class="msg">{c.message ?? (c.data ? JSON.stringify(c.data) : '')}</span>
                  <span class="time mono faint">{crumbTime(c.timestamp)}</span>
                </li>
              {/each}
            </ol>
          </section>
        {/if}

        {#if contexts.length}
          <section class="block">
            <h2 class="sec">Context</h2>
            <div class="ctx">
              {#each contexts as c (c.key)}
                <div class="card ctxcard">
                  <div class="ctxname">{c.key}</div>
                  <dl>
                    {#each c.values.slice(0, 10) as [k, v]}<dt>{k.replace(/_/g, ' ')}</dt><dd title={String(v)}>{String(v)}</dd>{/each}
                  </dl>
                </div>
              {/each}
            </div>
          </section>
        {/if}

        {#if event.tags.length}
          <section class="block">
            <h2 class="sec">Tags</h2>
            <div class="tags">
              {#each event.tags as t}
                <a class="tagchip" href="{base}/issues?query={encodeURIComponent(`${t.key}:"${t.value}"`)}&tab=all" use:link><span class="k">{t.key}</span><span class="v">{t.value}</span></a>
              {/each}
            </div>
          </section>
        {/if}

        {#if event.attachments.length}
          <section class="block">
            <h2 class="sec">Attachments</h2>
            <ul class="atts card">
              {#each event.attachments as a}
                <li>
                  <span class="mono">{a.name}</span><span class="faint">{a.type.replace('event.', '')} · {bytes(a.size)}</span>
                  {#if a.type !== 'event.minidump' || session.isAdmin}
                    <a class="btn small" href="/api/0/projects/{org}/{project.slug}/events/{event.eventID}/attachments/{a.id}/" download>Download</a>
                  {:else}<span class="faint">admins only</span>{/if}
                </li>
              {/each}
            </ul>
          </section>
        {/if}
      {:else}
        <div class="empty card">No event stored for this issue (it may have expired).</div>
      {/if}

      {#if feedback.length}
        <section class="block">
          <h2 class="sec">Player feedback</h2>
          {#each feedback as f (f.id)}
            <blockquote class="card fb">
              <p>{f.comments}</p>
              <footer class="faint">{f.name ?? 'Anonymous'}{f.email ? ` · ${f.email}` : ''} · {ago(f.dateCreated)}
                {#if f.eventID}· <a class="lnk" href="{base}/issues/{issue.id}?event={f.eventID}" use:link>event</a>{/if}</footer>
            </blockquote>
          {/each}
        </section>
      {/if}
    </div>

    <aside class="side">
      <div class="card stats">
        <div class="stat"><div class="label">Events</div><div class="big">{compact(issue.count)}</div></div>
        <div class="stat"><div class="label">Players</div><div class="big">{compact(issue.userCount)}</div></div>
        <div class="graph">
          <div class="label">Last 24 hours</div>
          <Sparkline points={issue.stats['24h'] ?? []} width={260} height={36} color={issue.isCrash ? 'var(--fatal)' : 'var(--text-3)'} highlight={issue.isCrash ? 'var(--fatal)' : 'var(--text-2)'} />
          <div class="label" style="margin-top:10px">Last 14 days</div>
          <Sparkline points={issue.stats['30d'] ?? []} width={260} height={36} />
        </div>
        <dl class="seen">
          <dt>First seen</dt><dd>{ago(issue.firstSeen)}{issue.firstRelease ? ` in ${issue.firstRelease.version.split('@').pop()}` : ''}</dd>
          <dt>Last seen</dt><dd>{ago(issue.lastSeen)}{issue.lastRelease ? ` in ${issue.lastRelease.version.split('@').pop()}` : ''}</dd>
        </dl>
      </div>

      {#if issue.tags?.length}
        <div class="card taglist">
          {#each issue.tags.filter((t) => !['level', 'user', 'mechanism', 'handled'].includes(t.key)) as t (t.key)}
            <div class="tagbox">
              <div class="tagkey">{t.key}</div>
              {#each t.topValues.slice(0, 3) as v}
                {@const pct = Math.round((v.count / Math.max(1, t.totalValues)) * 100)}
                <div class="bar" title="{v.value}: {v.count}">
                  <span class="fill" style="width:{pct}%"></span>
                  <span class="bv">{v.value}</span><span class="bp">{pct}%</span>
                </div>
              {/each}
            </div>
          {/each}
        </div>
      {/if}

      {#if issue.activity?.length}
        <div class="card act">
          <div class="label">Activity</div>
          <ol>
            {#each issue.activity.slice(0, 8) as a (a.id)}
              <li><span>{a.type.replace(/^set_/, '').replace(/_/g, ' ')}</span><span class="faint">{ago(a.dateCreated)}</span></li>
            {/each}
          </ol>
        </div>
      {/if}

      {#if issue.grouping}
        <details class="card grouping">
          <summary>Grouped by {issue.grouping.variant}</summary>
          <ul class="mono">{#each issue.grouping.components.slice(0, 20) as c}<li>{c}</li>{/each}</ul>
        </details>
      {/if}
    </aside>
  </div>
{/if}

<style>
  .back { font-size: 13px; display: inline-block; margin-bottom: 10px; }
  .back:hover { color: var(--text); }
  .head { display: flex; justify-content: space-between; gap: 24px; align-items: flex-start; padding-bottom: 18px; border-bottom: 1px solid var(--line); margin-bottom: 18px; }
  .titles { min-width: 0; }
  .badges { display: flex; gap: 8px; align-items: center; margin-bottom: 8px; }
  .short { font-weight: 650; color: var(--text-2); font-size: 13px; }
  .lvl { font-size: 12px; color: var(--lvl); font-weight: 600; text-transform: capitalize; }
  h1 { font-size: 22px; line-height: 1.3; display: flex; flex-wrap: wrap; gap: 0 10px; }
  h1 .type { font-weight: 700; }
  h1 .value { font-weight: 450; color: var(--text-2); word-break: break-word; }
  .culprit { margin-top: 6px; color: var(--text-2); font-size: 13px; word-break: break-all; }
  .actions { display: flex; gap: 8px; flex-shrink: 0; }
  .split { position: relative; display: flex; }
  .split .btn.primary:first-child { border-radius: var(--radius) 0 0 var(--radius); }
  .caret { border-radius: 0 var(--radius) var(--radius) 0 !important; border-left: 1px solid #4a5160 !important; padding: 0 8px; }
  .kbd.dark { background: transparent; color: #c9cdd6; border-color: #5a6170; }
  .menu { position: absolute; right: 0; top: 36px; z-index: 10; min-width: 230px; padding: 4px; box-shadow: var(--shadow); display: flex; flex-direction: column; }
  .menu button { all: unset; display: flex; justify-content: space-between; align-items: center; padding: 7px 10px; border-radius: 6px; cursor: pointer; font-size: 13px; }
  .menu button:hover { background: var(--bg); }

  .layout { display: grid; grid-template-columns: minmax(0, 1fr) 300px; gap: 24px; align-items: start; }
  .block { margin-bottom: 26px; }
  .sec { font-size: 13px; text-transform: uppercase; letter-spacing: 0.06em; color: var(--text-2); font-weight: 650; margin-bottom: 10px; }
  .sec-row { display: flex; gap: 8px; align-items: baseline; }
  .sec-toggle { all: unset; display: flex; gap: 10px; align-items: baseline; cursor: pointer; }
  .evbar { display: flex; justify-content: space-between; align-items: center; padding: 8px 10px 8px 14px; margin-bottom: 18px; gap: 12px; }
  .evinfo { display: flex; gap: 12px; align-items: center; font-size: 13px; flex-wrap: wrap; }
  .chip { background: var(--bg); border: 1px solid var(--line); padding: 1px 8px; border-radius: 10px; font-size: 12px; }
  .evnav { display: flex; gap: 4px; }
  .notice { background: var(--warning-soft); color: #6b5208; border-radius: 8px; padding: 10px 14px; margin-bottom: 18px; font-size: 13px; }
  .exc-head { display: flex; align-items: center; gap: 10px; margin-bottom: 4px; }
  .exc-head h2 { font-size: 16px; }
  .raw { margin-left: auto; font-size: 12px; display: flex; gap: 6px; align-items: center; cursor: pointer; }
  .exc-value { margin: 0 0 12px; color: var(--text-2); white-space: pre-wrap; word-break: break-word; }
  .message { margin: 0; padding: 12px 14px; background: var(--surface); border: 1px solid var(--line); border-radius: 8px; white-space: pre-wrap; }
  .thread { margin-bottom: 8px; }
  .thread summary { cursor: pointer; padding: 6px 2px; font-size: 13px; }

  .crumbs { list-style: none; margin: 0; padding: 6px 0; }
  .crumb { display: grid; grid-template-columns: 22px 150px 1fr auto; gap: 10px; align-items: baseline; padding: 4px 14px 4px 8px; font-size: 13px; }
  .crumb.last { background: #fff8e6; }
  .crumb .dot { width: 7px; height: 7px; border-radius: 50%; background: var(--text-3); justify-self: center; align-self: center; }
  .crumb.lvl-error .dot, .crumb.lvl-fatal .dot { background: var(--fatal); }
  .crumb.lvl-warning .dot { background: var(--warning); }
  .crumb .cat { color: var(--text-2); font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .crumb .msg { word-break: break-word; }
  .crumbs .more button { all: unset; cursor: pointer; padding: 4px 14px; font-size: 12.5px; color: var(--accent); }

  .ctx { display: grid; grid-template-columns: repeat(auto-fill, minmax(260px, 1fr)); gap: 10px; }
  .ctxcard { padding: 10px 14px; }
  .ctxname { font-weight: 650; text-transform: uppercase; font-size: 11.5px; letter-spacing: 0.06em; color: var(--text-2); margin-bottom: 6px; }
  .ctxcard dl { display: grid; grid-template-columns: 110px 1fr; gap: 2px 10px; margin: 0; font-size: 12.5px; }
  .ctxcard dt { color: var(--text-3); text-transform: capitalize; }
  .ctxcard dd { margin: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  .tags { display: flex; flex-wrap: wrap; gap: 6px; }
  .tagchip { display: inline-flex; border: 1px solid var(--line); border-radius: 6px; overflow: hidden; font-size: 12px; background: var(--surface); }
  .tagchip .k { padding: 2px 7px; background: var(--bg); color: var(--text-2); }
  .tagchip .v { padding: 2px 7px; }
  .tagchip:hover { border-color: var(--text-3); }
  .atts { list-style: none; margin: 0; padding: 4px 0; }
  .atts li { display: flex; gap: 12px; align-items: center; padding: 6px 14px; }
  .atts li .faint { flex: 1; font-size: 12.5px; }
  .fb { margin: 0 0 10px; padding: 12px 16px; }
  .fb p { margin: 0 0 6px; white-space: pre-wrap; }
  .fb footer { font-size: 12.5px; }

  .side { display: flex; flex-direction: column; gap: 12px; position: sticky; top: 72px; }
  .stats { padding: 14px; display: grid; grid-template-columns: 1fr 1fr; gap: 10px; }
  .stat .big { font-size: 22px; font-weight: 650; }
  .label { font-size: 12px; color: var(--text-2); margin-bottom: 4px; }
  .graph { grid-column: 1 / -1; }
  .seen { grid-column: 1 / -1; display: grid; grid-template-columns: 80px 1fr; gap: 4px 10px; margin: 0; font-size: 12.5px; }
  .seen dt { color: var(--text-3); }
  .seen dd { margin: 0; }
  .taglist { padding: 12px 14px; display: flex; flex-direction: column; gap: 12px; }
  .tagkey { font-size: 12px; font-weight: 600; margin-bottom: 4px; }
  .bar { position: relative; height: 22px; display: flex; align-items: center; gap: 6px; padding: 0 6px; font-size: 12px; border-radius: 4px; overflow: hidden; margin-bottom: 2px; background: var(--bg); }
  .bar .fill { position: absolute; left: 0; top: 0; bottom: 0; background: #e4e9f7; transition: width 400ms var(--ease); }
  .bar .bv { position: relative; flex: 1; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .bar .bp { position: relative; color: var(--text-2); }
  .act { padding: 12px 14px; }
  .act ol { list-style: none; margin: 0; padding: 0; font-size: 12.5px; }
  .act li { display: flex; justify-content: space-between; padding: 3px 0; text-transform: capitalize; }
  .grouping { padding: 10px 14px; font-size: 12.5px; }
  .grouping summary { cursor: pointer; color: var(--text-2); }
  .grouping ul { margin: 8px 0 0; padding-left: 16px; font-size: 11.5px; color: var(--text-2); word-break: break-all; }
  .lnk { color: var(--accent); }

  @media (max-width: 1000px) {
    .layout { grid-template-columns: 1fr; }
    .side { position: static; }
  }
</style>
