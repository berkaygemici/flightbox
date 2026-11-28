<script lang="ts">
  import { fade, fly, slide } from 'svelte/transition';
  import { api, type Breadcrumb, type Event, type ExceptionValue, type Feedback, type Issue, type Project, type Thread } from '../lib/api';
  import { ago, bytes, compact, dateTime, dropRepeat, shortCulprit, shortType, splitTitle } from '../lib/format';
  import Icon from '../lib/Icon.svelte';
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
  let showThreads = $state(false);
  let showAllCrumbs = $state(false);
  let rawFrames = $state(false);
  let flash = $state<string | null>(null);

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
    } catch {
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

  async function change(body: Record<string, unknown>, note: string) {
    busy = true;
    menu = null;
    try {
      issue = { ...(issue as Issue), ...(await api.put<Issue>(`/organizations/${org}/issues/${issueId}/`, body)) };
      flash = note;
      setTimeout(() => (flash = null), 2200);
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
  const shownCrumbs = $derived(showAllCrumbs ? crumbs : crumbs.slice(-10));
  // For a message event, the single (current) thread's stack is the stack.
  const messageStack = $derived(!exceptions.length && otherThreads.length === 1 ? otherThreads[0] : null);

  const title = $derived(issue ? splitTitle(issue.title, issue.metadata?.type) : { type: '', value: '' });
  const CONTEXT_ORDER = ['os', 'device', 'gpu', 'runtime', 'app', 'unity'];
  const CONTEXT_ICON: Record<string, 'cpu' | 'cube' | 'user' | 'tag'> = { os: 'cpu', device: 'cpu', gpu: 'cpu', runtime: 'cube', app: 'cube', unity: 'cube' };
  const contexts = $derived.by(() => {
    const c = event?.contexts ?? {};
    const keys = [...CONTEXT_ORDER.filter((k) => c[k]), ...Object.keys(c).filter((k) => !CONTEXT_ORDER.includes(k) && k !== 'trace' && k !== 'feedback')];
    return keys
      .map((k) => ({ key: k, values: Object.entries(c[k]).filter(([kk, v]) => kk !== 'type' && v !== null && v !== '' && typeof v !== 'object') }))
      .filter((c) => c.values.length);
  });

  // Byte sizes and timestamps in contexts read better formatted (Sentry does the same).
  function ctxValue(ctx: string, k: string, v: unknown): string {
    // GPU memory is reported in megabytes (sentry-dotnet src/Sentry/Protocol/Gpu.cs), the others in bytes.
    if (ctx === 'gpu' && k === 'memory_size' && typeof v === 'number') return bytes(v * 1024 * 1024);
    if (typeof v === 'number' && /(memory|storage|size)$/.test(k) && !/texture|count/.test(k) && v > 4096) return bytes(v);
    if (typeof v === 'string' && /(_time|_start_time)$/.test(k) && !Number.isNaN(Date.parse(v))) return dateTime(v);
    return String(v);
  }

  function crumbTime(t: string | number | undefined): string {
    if (t === undefined) return '';
    const d = typeof t === 'number' ? new Date(t * 1000) : new Date(t);
    return d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false });
  }
  function crumbText(c: Breadcrumb): string {
    if (c.message) return c.message;
    if (!c.data) return '';
    return Object.entries(c.data).map(([k, v]) => `${k}=${typeof v === 'object' ? JSON.stringify(v) : v}`).join('  ');
  }

  function onKey(e: KeyboardEvent) {
    const t = e.target as HTMLElement;
    if (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || e.metaKey || e.ctrlKey || e.altKey) return;
    if (e.key === 'Escape') { if (menu) menu = null; else router.go(`${base}/issues`); }
    else if (e.key === 'r' && issue?.status !== 'resolved') change({ status: 'resolved' }, 'Resolved');
    else if (e.key === 'u' && issue?.status !== 'unresolved') change({ status: 'unresolved' }, 'Reopened');
    else if (e.key === 'i' && issue?.status !== 'ignored') change({ status: 'ignored', substatus: 'archived_until_escalating' }, 'Ignored until it escalates');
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
  const shortRel = (v: string | undefined | null) => (v ? v.split('@').pop() : '');
  const activityLabel = (t: string) =>
    ({ set_resolved: 'Resolved', set_unresolved: 'Reopened', set_ignored: 'Ignored', set_regression: 'Regressed', first_seen: 'First seen', merge: 'Merged', set_resolved_in_release: 'Resolved in release', set_escalating: 'Escalating' } as Record<string, string>)[t] ??
    t.replace(/^set_/, '').replace(/_/g, ' ');
</script>

<svelte:window onkeydown={onKey} onclick={(e) => { if (menu && !(e.target as HTMLElement).closest('.actions')) menu = null; }} />

{#if error}
  <div class="empty"><strong>Could not open this issue</strong>{error} · <a href="{base}/issues" use:link class="lnk">Back to issues</a></div>
{:else if !issue}
  <div class="empty"><div class="spin"></div></div>
{:else}
  <nav class="crumbs-nav">
    <a href="{base}/issues" use:link class="back"><Icon name="arrow-left" size={14} /> Issues</a>
    <Icon name="chevron-right" size={12} />
    <span class="mono">{issue.shortId}</span>
  </nav>

  <header class="head lvl-{issue.level}">
    <div class="titles">
      <div class="pills">
        <span class="level"><span class="glyph"></span>{issue.level}</span>
        {#if issue.isCrash}<span class="pill crash">Crash</span>{/if}
        {#if issue.substatus === 'regressed'}<span class="pill regressed">Regressed</span>{/if}
        {#if issue.substatus === 'new'}<span class="pill new">New</span>{/if}
        {#if issue.substatus === 'escalating'}<span class="pill escalating">Escalating</span>{/if}
        {#key statusLabel}{#if statusLabel}<span class="pill {issue.status === 'resolved' ? 'good' : 'plain'}" in:fly={{ y: 4, duration: 220 }}>{statusLabel}</span>{/if}{/key}
      </div>
      <h1>{title.type ? shortType(title.type) : title.value}</h1>
      {#if title.type && title.value}<p class="value">{title.value}</p>{/if}
      {#if issue.culprit}<p class="culprit" title={issue.culprit}><Icon name="file" size={13} />{shortCulprit(issue.culprit)}</p>{/if}
    </div>
    <div class="actions">
      {#if flash}<span class="flash" transition:fade={{ duration: 150 }}><Icon name="check" size={13} stroke={2} />{flash}</span>{/if}
      {#if issue.status === 'unresolved'}
        <div class="split">
          <button class="btn primary main-btn" disabled={busy} onclick={() => change({ status: 'resolved' }, 'Resolved')}><Icon name="check" size={14} stroke={2} /> Resolve <span class="kbd inv">r</span></button>
          <button class="btn primary caret" disabled={busy} aria-label="More resolve options" onclick={() => (menu = menu === 'resolve' ? null : 'resolve')}><Icon name="chevron-down" size={14} /></button>
          {#if menu === 'resolve'}
            <div class="menu right" transition:fly={{ y: -4, duration: 120 }}>
              <button onclick={() => change({ status: 'resolved' }, 'Resolved')}>Resolve now <span class="kbd">r</span></button>
              <button onclick={() => change({ status: 'resolvedInNextRelease' }, 'Resolved in next release')}>In the next release</button>
              <button onclick={() => change({ status: 'resolved', statusDetails: { inRelease: 'latest' } }, 'Resolved in current release')}>
                In the current release{#if issue.lastRelease}<span class="faint mono">{shortRel(issue.lastRelease.version)}</span>{/if}
              </button>
            </div>
          {/if}
        </div>
        <div class="split">
          <button class="btn" disabled={busy} onclick={() => (menu = menu === 'ignore' ? null : 'ignore')}><Icon name="eye-off" size={14} /> Ignore <Icon name="chevron-down" size={13} /></button>
          {#if menu === 'ignore'}
            <div class="menu right" transition:fly={{ y: -4, duration: 120 }}>
              <button onclick={() => change({ status: 'ignored', substatus: 'archived_until_escalating' }, 'Ignored until it escalates')}>Until it escalates <span class="kbd">i</span></button>
              <div class="sep"></div>
              <div class="hint">For a while</div>
              <button onclick={() => change({ status: 'ignored', statusDetails: { ignoreDuration: 60 } }, 'Ignored for 1 hour')}>1 hour</button>
              <button onclick={() => change({ status: 'ignored', statusDetails: { ignoreDuration: 1440 } }, 'Ignored for 24 hours')}>24 hours</button>
              <button onclick={() => change({ status: 'ignored', statusDetails: { ignoreDuration: 10080 } }, 'Ignored for a week')}>1 week</button>
              <div class="sep"></div>
              <div class="hint">Until it happens again</div>
              <button onclick={() => change({ status: 'ignored', statusDetails: { ignoreCount: 100 } }, 'Ignored until 100 more events')}>100 more events</button>
              <button onclick={() => change({ status: 'ignored', statusDetails: { ignoreUserCount: 10 } }, 'Ignored until 10 more players')}>10 more players</button>
              <div class="sep"></div>
              <button onclick={() => change({ status: 'ignored', substatus: 'archived_forever' }, 'Ignored forever')}>Forever</button>
            </div>
          {/if}
        </div>
      {:else}
        <button class="btn" disabled={busy} onclick={() => change({ status: 'unresolved' }, 'Reopened')}><Icon name="undo" size={14} /> Reopen <span class="kbd">u</span></button>
      {/if}
    </div>
  </header>

  <section class="facts panel">
    <div class="fact">
      <div class="eyebrow">Events</div>
      <div class="big">{compact(issue.count)}</div>
    </div>
    <div class="fact">
      <div class="eyebrow">Players</div>
      <div class="big">{compact(issue.userCount)}</div>
    </div>
    <div class="fact">
      <div class="eyebrow">First seen</div>
      <div class="when">{ago(issue.firstSeen)}</div>
      <div class="sub">{issue.firstRelease ? `in ${shortRel(issue.firstRelease.version)}` : dateTime(issue.firstSeen)}</div>
    </div>
    <div class="fact">
      <div class="eyebrow">Last seen</div>
      <div class="when">{ago(issue.lastSeen)}</div>
      <div class="sub">{issue.lastRelease ? `in ${shortRel(issue.lastRelease.version)}` : dateTime(issue.lastSeen)}</div>
    </div>
    <div class="fact wide">
      <div class="eyebrow">Last 24 hours</div>
      <Sparkline points={issue.stats['24h'] ?? []} width={220} height={34} tone={issue.isCrash ? 'crash' : 'ink'} />
    </div>
    <div class="fact wide">
      <div class="eyebrow">Last 14 days</div>
      <Sparkline points={issue.stats['30d'] ?? []} width={220} height={34} tone={issue.isCrash ? 'crash' : 'ink'} />
    </div>
  </section>

  <div class="layout">
    <div class="primary">
      {#if event}
        <div class="evbar">
          <div class="evinfo">
            <span class="eyebrow">Event</span>
            <span class="mono evid" title={event.eventID}>{event.eventID.slice(0, 10)}</span>
            <span class="muted">{dateTime(event.dateCreated)}</span>
            {#if event.release}<span class="chip mono">{event.release.version}</span>{/if}
            {#if event.environment}<span class="chip">{event.environment}</span>{/if}
          </div>
          <div class="evnav">
            <button class="btn sm ghost" onclick={() => router.setQuery({ event: 'oldest' }, { replace: false })}>First</button>
            <button class="btn sm icon" disabled={!event.previousEventID} onclick={() => router.setQuery({ event: event?.previousEventID }, { replace: false })} title="Older event  [" aria-label="Older event"><Icon name="chevron-left" size={14} /></button>
            <button class="btn sm icon" disabled={!event.nextEventID} onclick={() => router.setQuery({ event: event?.nextEventID }, { replace: false })} title="Newer event  ]" aria-label="Newer event"><Icon name="chevron-right" size={14} /></button>
            <button class="btn sm ghost" onclick={() => router.setQuery({ event: null }, { replace: false })}>Latest</button>
          </div>
        </div>

        {#if event.errors?.length}
          <div class="notice">
            {#each event.errors as er}<div><b>Processing</b> {er.type.replace(/_/g, ' ')}{er.message ? ` · ${er.message}` : ''}</div>{/each}
          </div>
        {/if}

        {#each [...exceptions].reverse() as exc, i}
          {@const value = dropRepeat(exc.type ?? '', exc.value ?? '')}
          <section class="block">
            <div class="sec-head">
              <h2>{i === 0 ? 'Exception' : 'Caused by'}</h2>
              {#if i === 0 && exc.stacktrace?.frames?.length}
                <label class="toggle"><input type="checkbox" bind:checked={rawFrames} /> Show all frames</label>
              {/if}
            </div>
            <div class="exc">
              <div class="exc-type">
                {#if !(i === 0 && exc.type === shortType(title.type))}<span class="mono">{exc.type ?? 'Error'}</span>{/if}
                {#if exc.mechanism?.type}
                  <span class="pill plain">{exc.mechanism.type}</span>
                  {#if exc.mechanism.handled === false}<span class="pill crash">unhandled</span>{:else if exc.mechanism.handled}<span class="pill plain">handled</span>{/if}
                {/if}
              </div>
              {#if value}<p class="exc-value">{value}</p>{/if}
            </div>
            {#if exc.stacktrace?.frames?.length}
              <StackTrace frames={exc.stacktrace.frames} platform={event.platform} expandAll={rawFrames} />
            {/if}
          </section>
        {/each}

        {#if message && !exceptions.length}
          <section class="block">
            <div class="sec-head"><h2>Message</h2></div>
            <pre class="message">{message.formatted ?? message.message}</pre>
          </section>
        {/if}
        {#if messageStack?.stacktrace}
          <section class="block">
            <div class="sec-head"><h2>Stack trace</h2><label class="toggle"><input type="checkbox" bind:checked={rawFrames} /> Show all frames</label></div>
            <StackTrace frames={messageStack.stacktrace.frames} platform={event.platform} expandAll={rawFrames} />
          </section>
        {/if}

        {#if otherThreads.length && !messageStack}
          <section class="block">
            <button class="sec-head fold" onclick={() => (showThreads = !showThreads)} aria-expanded={showThreads}>
              <h2>Other threads</h2><span class="count">{otherThreads.length}</span>
              <span class="chev" class:open={showThreads}><Icon name="chevron-down" size={14} /></span>
            </button>
            {#if showThreads}
              <div class="threads" transition:slide={{ duration: 200 }}>
                {#each otherThreads as t (t.id)}
                  <details class="thread">
                    <summary>
                      <Icon name="chevron-right" size={12} />
                      <span class="mono tid">#{t.id}</span>
                      <span class="tname">{t.name ?? 'unnamed thread'}</span>
                      {#if t.crashed}<span class="pill crash">crashed</span>{/if}
                      <span class="faint frames-n">{t.stacktrace?.frames.length} frames</span>
                    </summary>
                    <div class="thread-body"><StackTrace frames={t.stacktrace?.frames ?? []} platform={event.platform} /></div>
                  </details>
                {/each}
              </div>
            {/if}
          </section>
        {/if}

        {#if crumbs.length}
          <section class="block">
            <div class="sec-head"><h2>Breadcrumbs</h2><span class="count">{crumbs.length}</span><span class="faint hint-r">what happened before</span></div>
            <ol class="timeline panel">
              {#if crumbs.length > shownCrumbs.length}
                <li class="earlier"><button onclick={() => (showAllCrumbs = true)}>Show {crumbs.length - shownCrumbs.length} earlier</button></li>
              {/if}
              {#each shownCrumbs as c, i}
                <li class="crumb lvl-{c.level ?? 'info'}" class:last={i === shownCrumbs.length - 1} class:bad={c.level === 'error' || c.level === 'fatal'}>
                  <span class="t mono">{crumbTime(c.timestamp)}</span>
                  <span class="rail"><span class="node"></span></span>
                  <span class="cat">{c.category ?? c.type ?? 'default'}</span>
                  <span class="msg">{crumbText(c)}</span>
                </li>
              {/each}
            </ol>
          </section>
        {/if}

        {#if contexts.length}
          <section class="block">
            <div class="sec-head"><h2>Context</h2></div>
            <div class="ctx">
              {#each contexts as c (c.key)}
                <div class="ctxcard panel">
                  <div class="ctxname"><Icon name={CONTEXT_ICON[c.key] ?? 'tag'} size={13} />{c.key}</div>
                  <dl>
                    {#each c.values.slice(0, 12) as [k, v]}<dt>{k.replace(/_/g, ' ')}</dt><dd title={String(v)}>{ctxValue(c.key, k, v)}</dd>{/each}
                  </dl>
                </div>
              {/each}
            </div>
          </section>
        {/if}

        {#if event.tags.length}
          <section class="block">
            <div class="sec-head"><h2>Tags</h2><span class="faint hint-r">click to filter</span></div>
            <div class="tags">
              {#each event.tags as t}
                <a class="tagchip" href="{base}/issues?query={encodeURIComponent(`${t.key}:"${t.value}"`)}&tab=all" use:link><span class="k">{t.key}</span><span class="v">{t.value}</span></a>
              {/each}
            </div>
          </section>
        {/if}

        {#if event.attachments.length}
          <section class="block">
            <div class="sec-head"><h2>Attachments</h2><span class="count">{event.attachments.length}</span></div>
            <ul class="atts panel">
              {#each event.attachments as a}
                <li>
                  <span class="att-ic"><Icon name="file" size={15} /></span>
                  <span class="att-name mono">{a.name}</span>
                  <span class="faint">{a.type.replace('event.', '')}</span>
                  <span class="faint mono">{bytes(a.size)}</span>
                  {#if a.type !== 'event.minidump' || session.isAdmin}
                    <a class="btn sm" href="/api/0/projects/{org}/{project.slug}/events/{event.eventID}/attachments/{a.id}/" download><Icon name="download" size={14} /> Download</a>
                  {:else}<span class="faint locked"><Icon name="shield" size={13} /> admins only</span>{/if}
                </li>
              {/each}
            </ul>
          </section>
        {/if}
      {:else}
        <div class="empty panel"><strong>No event stored</strong>It may have expired under the retention settings.</div>
      {/if}

      {#if feedback.length}
        <section class="block">
          <div class="sec-head"><h2>Player feedback</h2><span class="count">{feedback.length}</span></div>
          {#each feedback as f (f.id)}
            <blockquote class="fb panel">
              <p>“{f.comments}”</p>
              <footer>
                <span class="avatar">{(f.name ?? 'A').slice(0, 1).toUpperCase()}</span>
                {f.name ?? 'Anonymous'}{#if f.email}<span class="faint"> · {f.email}</span>{/if}
                <span class="faint"> · {ago(f.dateCreated)}</span>
                {#if f.eventID}<a class="lnk" href="{base}/issues/{issue.id}?event={f.eventID}" use:link>open event</a>{/if}
              </footer>
            </blockquote>
          {/each}
        </section>
      {/if}
    </div>

    <aside class="side">
      {#if issue.tags?.length}
        <div class="sidebox">
          <h3 class="eyebrow">Distribution</h3>
          {#each issue.tags.filter((t) => !['level', 'user', 'mechanism', 'handled'].includes(t.key)) as t (t.key)}
            <div class="tagbox">
              <div class="tagkey">{t.key}{#if t.uniqueValues > 1}<span class="faint"> · {t.uniqueValues}</span>{/if}</div>
              {#each t.topValues.slice(0, 3) as v}
                {@const pct = Math.round((v.count / Math.max(1, t.totalValues)) * 100)}
                <a class="dist" href="{base}/issues?query={encodeURIComponent(`${t.key}:"${v.value}"`)}&tab=all" use:link title="{v.value}: {v.count}">
                  <span class="dv">{v.value}</span>
                  <span class="dp mono">{pct}%</span>
                  <span class="track"><span class="fill" style:width="{pct}%"></span></span>
                </a>
              {/each}
            </div>
          {/each}
        </div>
      {/if}

      {#if issue.activity?.length}
        <div class="sidebox">
          <h3 class="eyebrow">Activity</h3>
          <ol class="act">
            {#each issue.activity.slice(0, 8) as a (a.id)}
              <li><span class="adot"></span><span class="aname">{activityLabel(a.type)}</span><span class="faint">{ago(a.dateCreated)}</span></li>
            {/each}
          </ol>
        </div>
      {/if}

      {#if issue.grouping}
        <details class="sidebox grouping">
          <summary class="eyebrow">Grouping · {issue.grouping.variant} <Icon name="chevron-down" size={12} /></summary>
          <ul class="mono">{#each issue.grouping.components.slice(0, 20) as c}<li>{c}</li>{/each}</ul>
        </details>
      {/if}

      <div class="keys">
        <span><span class="kbd">r</span> resolve</span><span><span class="kbd">i</span> ignore</span>
        <span><span class="kbd">[</span><span class="kbd">]</span> events</span><span><span class="kbd">esc</span> back</span>
      </div>
    </aside>
  </div>
{/if}

<style>
  .crumbs-nav { display: flex; align-items: center; gap: 8px; color: var(--ink-3); font-size: 13px; margin-bottom: 18px; }
  .back { display: inline-flex; align-items: center; gap: 6px; color: var(--ink-2); }
  .back:hover { color: var(--ink); }

  .head { display: flex; justify-content: space-between; gap: 32px; align-items: flex-start; margin-bottom: 22px; }
  .titles { min-width: 0; }
  .pills { display: flex; gap: 8px; align-items: center; margin-bottom: 12px; flex-wrap: wrap; }
  .level { display: inline-flex; align-items: center; gap: 6px; font-size: 12px; font-weight: 600; text-transform: uppercase; letter-spacing: 0.06em; color: var(--lvl); margin-right: 4px; }
  .glyph { width: 8px; height: 8px; border-radius: 2px; background: var(--lvl); }
  h1 { font-size: 28px; line-height: 1.2; letter-spacing: -0.03em; font-weight: 650; word-break: break-word; }
  .value { margin-top: 8px; font-size: 16px; line-height: 1.45; color: var(--ink-2); word-break: break-word; max-width: 900px; }
  .culprit { display: inline-flex; align-items: center; gap: 7px; margin-top: 12px; padding: 4px 9px 4px 8px; font: 12.5px var(--mono); color: var(--ink-2); background: var(--sunk); border: 1px solid var(--line); border-radius: 6px; max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .culprit :global(svg) { flex-shrink: 0; color: var(--ink-3); }

  .actions { display: flex; gap: 8px; flex-shrink: 0; align-items: center; }
  .flash { display: inline-flex; align-items: center; gap: 6px; font-size: 12.5px; font-weight: 500; color: var(--good); margin-right: 6px; }
  .split { position: relative; display: flex; }
  .main-btn { border-radius: var(--r) 0 0 var(--r); }
  .caret { border-radius: 0 var(--r) var(--r) 0; border-left: 1px solid #3a3d44; width: 30px; padding: 0; }
  .kbd.inv { background: transparent; color: #a9acb4; border-color: #44474e; box-shadow: none; }
  .menu.right { right: 0; top: calc(100% + 6px); min-width: 240px; }

  .facts { display: grid; grid-template-columns: 0.7fr 0.7fr 1fr 1fr 1.4fr 1.4fr; margin-bottom: 28px; overflow: hidden; }
  .fact { padding: 14px 18px; border-right: 1px solid var(--line); min-width: 0; }
  .fact:last-child { border-right: 0; }
  .fact .eyebrow { margin-bottom: 8px; }
  .big { font: 600 26px/1.1 var(--mono); letter-spacing: -0.04em; font-variant-numeric: tabular-nums; }
  .when { font-size: 15px; font-weight: 600; }
  .sub { font-size: 12px; color: var(--ink-3); margin-top: 2px; font-family: var(--mono); }
  .fact.wide :global(svg) { width: 100%; }

  .layout { display: grid; grid-template-columns: minmax(0, 1fr) 300px; gap: 36px; align-items: start; }
  .primary { min-width: 0; }
  .block { margin-bottom: 32px; }
  .sec-head { display: flex; align-items: center; gap: 10px; margin-bottom: 12px; }
  .sec-head h2 { font-size: 15px; font-weight: 600; letter-spacing: -0.01em; }
  .sec-head.fold { all: unset; display: flex; align-items: center; gap: 10px; margin-bottom: 12px; cursor: pointer; }
  .sec-head.fold:hover h2 { text-decoration: underline; text-underline-offset: 3px; text-decoration-color: var(--ink-4); }
  .chev { display: inline-grid; color: var(--ink-3); transition: transform 180ms var(--ease); }
  .chev.open { transform: rotate(180deg); }
  .count { font: 600 11px/18px var(--mono); padding: 0 6px; border-radius: 9px; background: var(--sunk); color: var(--ink-2); box-shadow: inset 0 0 0 1px var(--line); }
  .hint-r { margin-left: auto; font-size: 12px; }
  .toggle { margin-left: auto; display: flex; align-items: center; gap: 7px; font-size: 12.5px; color: var(--ink-2); cursor: pointer; user-select: none; }

  .evbar { display: flex; justify-content: space-between; align-items: center; gap: 12px; padding: 0 0 14px; margin-bottom: 22px; border-bottom: 1px solid var(--line); flex-wrap: wrap; }
  .evinfo { display: flex; gap: 12px; align-items: center; font-size: 13px; flex-wrap: wrap; }
  .evid { font-size: 12.5px; color: var(--ink); }
  .chip { font-size: 12px; padding: 2px 8px; border-radius: 5px; background: var(--sunk); box-shadow: inset 0 0 0 1px var(--line); color: var(--ink-2); }
  .evnav { display: flex; gap: 4px; align-items: center; }
  .notice { background: var(--warning-bg); color: #6d4f00; border: 1px solid #f0e2b3; border-radius: var(--r); padding: 10px 14px; margin-bottom: 22px; font-size: 13px; }

  .exc { margin-bottom: 14px; }
  .exc-type { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; }
  .exc-type > .mono { font-size: 14.5px; font-weight: 600; color: var(--ink); }
  .exc-value { margin-top: 6px; color: var(--ink-2); white-space: pre-wrap; word-break: break-word; font-size: 14px; }
  .message { margin: 0; padding: 14px 16px; background: var(--sunk); border: 1px solid var(--line); border-radius: var(--r); white-space: pre-wrap; font: 13px/1.6 var(--mono); }

  .threads { display: flex; flex-direction: column; gap: 6px; }
  .thread { border: 1px solid var(--line); border-radius: var(--r); background: var(--canvas); }
  .thread summary { list-style: none; display: flex; align-items: center; gap: 10px; padding: 9px 12px; cursor: pointer; font-size: 13px; }
  .thread summary::-webkit-details-marker { display: none; }
  .thread summary :global(svg) { color: var(--ink-3); transition: transform 160ms var(--ease); }
  .thread[open] summary :global(svg) { transform: rotate(90deg); }
  .thread summary:hover { background: var(--sunk); }
  .tid { color: var(--ink-3); font-size: 12px; min-width: 36px; }
  .tname { font-weight: 500; }
  .frames-n { margin-left: auto; font-size: 12px; }
  .thread-body { padding: 0 10px 10px; }

  .timeline { list-style: none; margin: 0; padding: 8px 0; overflow: hidden; }
  .crumb { display: grid; grid-template-columns: 78px 18px 140px minmax(0, 1fr); align-items: start; gap: 10px; padding: 0 16px; font-size: 13px; }
  .crumb .t { color: var(--ink-3); font-size: 11.5px; padding-top: 6px; text-align: right; }
  .crumb .rail { position: relative; align-self: stretch; display: flex; justify-content: center; }
  .crumb .rail::before { content: ''; position: absolute; top: 0; bottom: 0; width: 1px; background: var(--line-2); }
  .crumb:first-child .rail::before, .earlier + .crumb .rail::before { top: 12px; }
  .crumb.last .rail::before { bottom: calc(100% - 12px); }
  .node { position: relative; margin-top: 9px; width: 9px; height: 9px; border-radius: 50%; background: var(--canvas); border: 2px solid var(--ink-4); }
  .crumb.lvl-warning .node { border-color: var(--warning); }
  .crumb.bad .node { border-color: var(--crash); background: var(--crash); }
  .crumb.last .node { border-color: var(--ink); background: var(--ink); box-shadow: 0 0 0 3px rgba(18, 19, 22, 0.1); }
  .crumb .cat { padding-top: 5px; font: 500 12px var(--mono); color: var(--ink-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .crumb .msg { padding: 4px 0 6px; word-break: break-word; line-height: 1.5; }
  .crumb.bad .msg { color: var(--crash); }
  .crumb.last { background: linear-gradient(90deg, transparent, #fbfaf6 30%); }
  .earlier button { all: unset; cursor: pointer; display: block; padding: 2px 16px 8px 122px; font-size: 12.5px; color: var(--ink-2); text-decoration: underline; text-decoration-color: var(--ink-4); text-underline-offset: 3px; }

  .ctx { columns: 3 280px; column-gap: 12px; }
  .ctxcard { padding: 12px 16px 14px; break-inside: avoid; margin-bottom: 12px; }
  .ctxname { display: flex; align-items: center; gap: 7px; font-weight: 600; text-transform: uppercase; font-size: 11.5px; letter-spacing: 0.06em; color: var(--ink-2); margin-bottom: 10px; }
  .ctxname :global(svg) { color: var(--ink-3); }
  .ctxcard dl { display: grid; grid-template-columns: 112px minmax(0, 1fr); gap: 5px 12px; margin: 0; font-size: 12.5px; }
  .ctxcard dt { color: var(--ink-3); text-transform: capitalize; }
  .ctxcard dd { margin: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--ink); }

  .tags { display: flex; flex-wrap: wrap; gap: 6px; }
  .tagchip { display: inline-flex; border: 1px solid var(--line); border-radius: 6px; overflow: hidden; font-size: 12px; background: var(--canvas); transition: border-color 120ms var(--ease); }
  .tagchip .k { padding: 3px 8px; background: var(--sunk); color: var(--ink-3); border-right: 1px solid var(--line); }
  .tagchip .v { padding: 3px 8px; color: var(--ink); font-family: var(--mono); font-size: 11.5px; }
  .tagchip:hover { border-color: var(--ink-3); }

  .atts { list-style: none; margin: 0; padding: 0; }
  .atts li { display: grid; grid-template-columns: 28px minmax(0, 1fr) auto 70px auto; gap: 12px; align-items: center; padding: 10px 14px; border-bottom: 1px solid var(--line); font-size: 13px; }
  .atts li:last-child { border-bottom: 0; }
  .att-ic { width: 28px; height: 28px; border-radius: 6px; display: grid; place-items: center; background: var(--sunk); color: var(--ink-2); }
  .att-name { font-weight: 500; color: var(--ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .locked { display: inline-flex; gap: 5px; align-items: center; font-size: 12px; }

  .fb { margin: 0 0 10px; padding: 16px 18px; }
  .fb p { font-size: 15px; line-height: 1.55; white-space: pre-wrap; }
  .fb footer { display: flex; align-items: center; gap: 4px; margin-top: 10px; font-size: 12.5px; flex-wrap: wrap; }
  .fb .lnk { margin-left: auto; }
  .avatar { width: 20px; height: 20px; border-radius: 50%; background: var(--sunk); box-shadow: inset 0 0 0 1px var(--line-2); display: inline-grid; place-items: center; font-size: 10.5px; font-weight: 600; margin-right: 4px; }

  .side { display: flex; flex-direction: column; gap: 26px; position: sticky; top: 24px; }
  .sidebox h3, .sidebox summary { margin-bottom: 12px; }
  .tagbox { margin-bottom: 14px; }
  .tagkey { font-size: 12.5px; font-weight: 600; margin-bottom: 6px; }
  .dist { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 2px 8px; padding: 3px 0 5px; font-size: 12.5px; }
  .dv { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--ink-2); }
  .dp { color: var(--ink-3); font-size: 11.5px; }
  .dist:hover .dv { color: var(--ink); }
  .track { grid-column: 1 / -1; height: 4px; border-radius: 2px; background: var(--sunk); box-shadow: inset 0 0 0 1px var(--line); overflow: hidden; }
  .fill { display: block; height: 100%; background: #9fa1a8; border-radius: 2px; transition: width 500ms var(--ease); }
  .act { list-style: none; margin: 0; padding: 0; font-size: 12.5px; }
  .act li { position: relative; display: flex; align-items: center; gap: 10px; padding: 5px 0; }
  .act li:not(:last-child)::after { content: ''; position: absolute; left: 3.5px; top: 18px; bottom: -6px; width: 1px; background: var(--line-2); }
  .adot { width: 8px; height: 8px; border-radius: 50%; border: 2px solid var(--ink-4); background: var(--canvas); flex-shrink: 0; }
  .aname { flex: 1; color: var(--ink); }
  .grouping summary { list-style: none; cursor: pointer; display: flex; align-items: center; gap: 6px; }
  .grouping summary::-webkit-details-marker { display: none; }
  .grouping ul { margin: 0; padding-left: 14px; font-size: 11.5px; color: var(--ink-2); word-break: break-all; line-height: 1.6; }
  .keys { display: flex; flex-wrap: wrap; gap: 8px 14px; font-size: 12px; color: var(--ink-3); padding-top: 14px; border-top: 1px solid var(--line); }
  .keys > span { display: inline-flex; align-items: center; gap: 4px; }

  @media (max-width: 1180px) {
    .facts { grid-template-columns: repeat(4, 1fr); }
    .fact.wide { display: none; }
  }
  @media (max-width: 1000px) {
    .layout { grid-template-columns: 1fr; }
    .side { position: static; }
    .head { flex-direction: column; }
  }
</style>
