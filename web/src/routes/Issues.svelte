<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { flip } from 'svelte/animate';
  import { fly, fade } from 'svelte/transition';
  import { api, type Issue, type Overview, type Project } from '../lib/api';
  import { ago, compact, percent, shortCulprit, splitTitle, shortType } from '../lib/format';
  import { link, router } from '../lib/router.svelte';
  import Sparkline from '../lib/Sparkline.svelte';

  let { project }: { project: Project } = $props();
  const base = $derived(`/${project.organization.slug}/${project.slug}`);
  const apiBase = $derived(`/projects/${project.organization.slug}/${project.slug}`);

  const TABS = [
    { key: 'unresolved', label: 'Unresolved', q: 'is:unresolved' },
    { key: 'crashes', label: 'Crashes', q: 'is:unresolved is:crash' },
    { key: 'new', label: 'New', q: 'is:new' },
    { key: 'regressed', label: 'Regressed', q: 'is:regressed' },
    { key: 'ignored', label: 'Ignored', q: 'is:ignored' },
    { key: 'resolved', label: 'Resolved', q: 'is:resolved' },
    { key: 'all', label: 'All', q: '' },
  ];
  const PERIODS = ['24h', '7d', '14d', '30d', '90d'];
  const SORTS = [
    { key: 'date', label: 'Last seen' },
    { key: 'priority', label: 'Priority' },
    { key: 'freq', label: 'Events' },
    { key: 'user', label: 'Users' },
    { key: 'new', label: 'First seen' },
  ];

  const tab = $derived(router.query.get('tab') ?? 'unresolved');
  const search = $derived(router.query.get('query') ?? '');
  const env = $derived(router.query.get('environment') ?? '');
  const period = $derived(router.query.get('statsPeriod') ?? '14d');
  const sort = $derived(router.query.get('sort') ?? 'date');

  let issues = $state<Issue[]>([]);
  let next = $state<string | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let overview = $state<Overview | null>(null);
  let environments = $state<string[]>([]);
  let selected = $state<Set<string>>(new Set());
  let cursor = $state(0);
  let searchText = $state('');
  let searchEl: HTMLInputElement | undefined = $state();
  /** Issues that just appeared or changed in a refresh, briefly highlighted. */
  let fresh = $state<Set<string>>(new Set());
  let known = new Map<string, string>();

  function listUrl(cursorParam?: string) {
    const t = TABS.find((x) => x.key === tab) ?? TABS[0];
    const q = [t.q, search].filter(Boolean).join(' ');
    const p = new URLSearchParams({ query: q, statsPeriod: period, sort, limit: '50' });
    if (env) p.set('environment', env);
    if (cursorParam) p.set('cursor', cursorParam);
    return `${apiBase}/issues/?${p}`;
  }

  async function load(opts: { quiet?: boolean } = {}) {
    if (!opts.quiet) loading = true;
    error = null;
    try {
      const page = await api.page<Issue>(listUrl());
      const changed = new Set<string>();
      if (opts.quiet) {
        for (const i of page.items) {
          const sig = `${i.count}:${i.status}:${i.substatus}`;
          if (known.get(i.id) !== sig) changed.add(i.id);
        }
      }
      known = new Map(page.items.map((i) => [i.id, `${i.count}:${i.status}:${i.substatus}`]));
      issues = page.items;
      next = page.next;
      if (changed.size) {
        fresh = changed;
        setTimeout(() => (fresh = new Set()), 1600);
      }
      cursor = Math.min(cursor, Math.max(0, issues.length - 1));
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    } finally {
      loading = false;
    }
  }

  async function loadMore() {
    if (!next) return;
    const page = await api.page<Issue>(listUrl(next));
    issues = [...issues, ...page.items];
    next = page.next;
  }

  async function loadOverview() {
    const p = new URLSearchParams({ statsPeriod: '24h' });
    if (env) p.set('environment', env);
    overview = await api.get<Overview>(`${apiBase}/overview/?${p}`).catch(() => null);
  }

  // Reload when the filters change.
  $effect(() => {
    void [tab, search, env, period, sort, apiBase];
    selected = new Set();
    searchText = search;
    load();
  });
  $effect(() => {
    void [env, apiBase];
    loadOverview();
  });

  let timer: ReturnType<typeof setInterval>;
  onMount(async () => {
    environments = (await api.get<{ name: string }[]>(`${apiBase}/environments/`).catch(() => [])).map((e) => e.name);
    timer = setInterval(() => {
      if (document.visibilityState === 'visible') {
        load({ quiet: true });
        loadOverview();
      }
    }, 20_000);
  });
  onDestroy(() => clearInterval(timer));

  function toggle(id: string) {
    const s = new Set(selected);
    if (s.has(id)) s.delete(id);
    else s.add(id);
    selected = s;
  }

  async function bulk(body: Record<string, unknown>, ids = [...selected]) {
    if (!ids.length) return;
    const qs = ids.map((i) => `id=${encodeURIComponent(i)}`).join('&');
    await api.put(`${apiBase}/issues/?${qs}`, body);
    selected = new Set();
    await load({ quiet: true });
    loadOverview();
  }

  function focusedIds(): string[] {
    if (selected.size) return [...selected];
    const i = issues[cursor];
    return i ? [i.id] : [];
  }

  function onKey(e: KeyboardEvent) {
    const t = e.target as HTMLElement;
    if (t.tagName === 'INPUT' || t.tagName === 'SELECT' || t.tagName === 'TEXTAREA') {
      if (e.key === 'Escape') t.blur();
      return;
    }
    if (e.metaKey || e.ctrlKey || e.altKey) return;
    switch (e.key) {
      case 'j': cursor = Math.min(issues.length - 1, cursor + 1); scrollToCursor(); break;
      case 'k': cursor = Math.max(0, cursor - 1); scrollToCursor(); break;
      case 'Enter': case 'o': if (issues[cursor]) router.go(`${base}/issues/${issues[cursor].id}`); break;
      case 'x': if (issues[cursor]) toggle(issues[cursor].id); break;
      case 'r': bulk({ status: 'resolved' }, focusedIds()); break;
      case 'i': bulk({ status: 'ignored', substatus: 'archived_until_escalating' }, focusedIds()); break;
      case 'u': bulk({ status: 'unresolved' }, focusedIds()); break;
      case '/': e.preventDefault(); searchEl?.focus(); break;
      default: return;
    }
  }

  function scrollToCursor() {
    document.querySelector(`[data-row="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  const latestHealth = $derived(overview?.releases.find((r) => r.health.sessions > 0) ?? null);
</script>

<svelte:window onkeydown={onKey} />

<section class="strip">
  <div class="cell chart">
    <div class="label">Events · 24h</div>
    {#if overview}
      <div class="chart-row">
        <div class="big">{compact(overview.events.reduce((a, p) => a + p[1], 0))}</div>
        <Sparkline points={overview.events} width={180} height={30} />
      </div>
    {:else}<div class="big faint">—</div>{/if}
  </div>
  <div class="cell chart">
    <div class="label">Crashes · 24h</div>
    {#if overview}
      {@const crashes = overview.crashes.reduce((a, p) => a + p[1], 0)}
      <div class="chart-row">
        <div class="big" class:alarm={crashes > 0}>{compact(crashes)}</div>
        <Sparkline points={overview.crashes} width={180} height={30} color="var(--fatal)" highlight="var(--fatal)" />
      </div>
    {:else}<div class="big faint">—</div>{/if}
  </div>
  <div class="cell">
    <div class="label">New issues</div>
    <div class="big">{overview ? overview.newIssues : '—'}</div>
  </div>
  <div class="cell">
    <div class="label">Regressions</div>
    <div class="big" class:regress={(overview?.regressions ?? 0) > 0}>{overview ? overview.regressions : '—'}</div>
  </div>
  <div class="cell">
    <div class="label">Players affected</div>
    <div class="big">{overview ? compact(overview.usersAffected) : '—'}</div>
  </div>
  <div class="cell">
    <div class="label" title={latestHealth?.version}>Crash-free · {latestHealth ? latestHealth.version.split('@').pop() : 'latest'}</div>
    <div class="big" class:alarm={(latestHealth?.health.crash_free_sessions ?? 100) < 99}>
      {latestHealth ? percent(latestHealth.health.crash_free_sessions) : '—'}
    </div>
  </div>
</section>

<section class="controls">
  <div class="tabs" role="tablist">
    {#each TABS as t (t.key)}
      <button role="tab" aria-selected={tab === t.key} class:active={tab === t.key} onclick={() => router.setQuery({ tab: t.key === 'unresolved' ? null : t.key })}>{t.label}</button>
    {/each}
  </div>
  <div class="filters">
    <form class="search" onsubmit={(e) => { e.preventDefault(); router.setQuery({ query: searchText.trim() || null }); }}>
      <svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><circle cx="7" cy="7" r="5" stroke="currentColor" fill="none" stroke-width="1.5" /><path d="M11 11l3.5 3.5" stroke="currentColor" stroke-width="1.5" /></svg>
      <input bind:this={searchEl} bind:value={searchText} placeholder="Search: release:1.2 os.name:Windows level:fatal …" aria-label="Search issues" />
      <span class="kbd">/</span>
    </form>
    <select class="input" value={env} onchange={(e) => router.setQuery({ environment: (e.target as HTMLSelectElement).value || null })} aria-label="Environment">
      <option value="">All environments</option>
      {#each environments as e}<option value={e}>{e}</option>{/each}
    </select>
    <select class="input" value={period} onchange={(e) => router.setQuery({ statsPeriod: (e.target as HTMLSelectElement).value })} aria-label="Period">
      {#each PERIODS as p}<option value={p}>Last {p}</option>{/each}
    </select>
    <select class="input" value={sort} onchange={(e) => router.setQuery({ sort: (e.target as HTMLSelectElement).value })} aria-label="Sort">
      {#each SORTS as s}<option value={s.key}>{s.label}</option>{/each}
    </select>
  </div>
</section>

<section class="card list">
  <div class="head">
    <div class="sel">
      <input type="checkbox" aria-label="Select all" checked={issues.length > 0 && selected.size === issues.length}
        onchange={(e) => (selected = (e.target as HTMLInputElement).checked ? new Set(issues.map((i) => i.id)) : new Set())} />
    </div>
    {#if selected.size}
      <div class="bulk" transition:fade={{ duration: 120 }}>
        <span class="muted">{selected.size} selected</span>
        <button class="btn small" onclick={() => bulk({ status: 'resolved' })}>Resolve</button>
        <button class="btn small" onclick={() => bulk({ status: 'resolvedInNextRelease' })}>Resolve in next release</button>
        <button class="btn small" onclick={() => bulk({ status: 'ignored', substatus: 'archived_until_escalating' })}>Ignore until escalating</button>
        {#if tab !== 'unresolved'}<button class="btn small" onclick={() => bulk({ status: 'unresolved' })}>Unresolve</button>{/if}
        <button class="btn small" disabled={selected.size < 2} onclick={() => bulk({ merge: 1 })}>Merge</button>
      </div>
    {:else}
      <div class="col-title faint">Issue</div>
      <div class="col faint graph-h">{period === '24h' ? '24h' : '24h'}</div>
      <div class="col faint num">Events</div>
      <div class="col faint num">Users</div>
    {/if}
  </div>

  {#if loading && !issues.length}
    <div class="empty"><div class="spin" style="margin: 0 auto"></div></div>
  {:else if error}
    <div class="empty">{error}</div>
  {:else if !issues.length}
    <div class="empty">
      {#if tab === 'unresolved' && !search}
        <strong>No unresolved issues.</strong>
        <p class="faint">Nothing is broken that anyone has reported. Events appear here within seconds of arriving.</p>
      {:else}No issues match.{/if}
    </div>
  {:else}
    {#each issues as issue, i (issue.id)}
      {@const t = splitTitle(issue.title, issue.metadata?.type)}
      <div
        class="row level-{issue.level}"
        class:focused={i === cursor}
        class:fresh={fresh.has(issue.id)}
        class:checked={selected.has(issue.id)}
        data-row={i}
        animate:flip={{ duration: 220 }}
        in:fly={{ y: -6, duration: 220 }}
        out:fly={{ x: 24, duration: 200 }}
        onmouseenter={() => (cursor = i)}
        role="presentation"
      >
        <div class="sel"><input type="checkbox" checked={selected.has(issue.id)} onchange={() => toggle(issue.id)} aria-label="Select {issue.shortId}" /></div>
        <a class="main" href="{base}/issues/{issue.id}" use:link>
          <div class="title">
            {#if t.type}<span class="type">{shortType(t.type)}</span>{/if}
            <span class="value">{t.value}</span>
          </div>
          <div class="meta">
            {#if issue.isCrash}<span class="badge crash">Crash</span>{/if}
            {#if issue.substatus === 'regressed'}<span class="badge regressed">Regressed</span>{/if}
            {#if issue.substatus === 'new'}<span class="badge new">New</span>{/if}
            {#if issue.substatus === 'escalating'}<span class="badge escalating">Escalating</span>{/if}
            {#if issue.status === 'resolved'}<span class="badge neutral">Resolved</span>{/if}
            {#if issue.status === 'ignored'}<span class="badge neutral">Ignored</span>{/if}
            <span class="short">{issue.shortId}</span>
            {#if issue.culprit}<span class="culprit mono" title={issue.culprit}>{shortCulprit(issue.culprit)}</span>{/if}
            <span class="faint">· {ago(issue.lastSeen)} · first {ago(issue.firstSeen)}{issue.lastRelease ? ` · ${issue.lastRelease.version.split('@').pop()}` : ''}</span>
          </div>
        </a>
        <div class="col graph"><Sparkline points={issue.stats['24h'] ?? []} width={96} height={22} color={issue.isCrash ? 'var(--fatal)' : 'var(--text-3)'} highlight={issue.isCrash ? 'var(--fatal)' : 'var(--text-2)'} /></div>
        <div class="col num count">{compact(issue.count)}</div>
        <div class="col num">{compact(issue.userCount)}</div>
      </div>
    {/each}
    {#if next}
      <div class="more"><button class="btn" onclick={loadMore}>Load more</button></div>
    {/if}
  {/if}
</section>

<p class="hints faint">
  <span class="kbd">j</span>/<span class="kbd">k</span> move · <span class="kbd">enter</span> open · <span class="kbd">x</span> select ·
  <span class="kbd">r</span> resolve · <span class="kbd">i</span> ignore · <span class="kbd">u</span> unresolve · <span class="kbd">/</span> search
</p>

<style>
  .strip { display: grid; grid-template-columns: 1.6fr 1.6fr 1fr 1fr 1fr 1.2fr; gap: 1px; background: var(--line); border: 1px solid var(--line); border-radius: 10px; overflow: hidden; margin-bottom: 18px; }
  .cell { background: var(--surface); padding: 12px 16px; min-width: 0; }
  .label { font-size: 12px; color: var(--text-2); margin-bottom: 4px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .big { font-size: 22px; font-weight: 600; letter-spacing: -0.02em; transition: color 300ms var(--ease); }
  .big.alarm { color: var(--fatal); }
  .big.regress { color: var(--regressed); }
  .chart-row { display: flex; align-items: flex-end; justify-content: space-between; gap: 12px; }

  .controls { display: flex; align-items: center; justify-content: space-between; gap: 16px; margin-bottom: 10px; flex-wrap: wrap; }
  .tabs { display: flex; gap: 2px; background: #ecebe6; padding: 3px; border-radius: 8px; }
  .tabs button { border: 0; background: none; padding: 5px 11px; border-radius: 6px; cursor: pointer; color: var(--text-2); font-weight: 500; font-size: 13px; }
  .tabs button.active { background: var(--surface); color: var(--text); box-shadow: 0 1px 2px rgba(0, 0, 0, 0.08); }
  .filters { display: flex; gap: 8px; align-items: center; flex: 1; justify-content: flex-end; min-width: 0; }
  .filters select { max-width: 170px; }
  .search { display: flex; align-items: center; gap: 8px; height: 32px; padding: 0 8px 0 10px; border: 1px solid var(--line-strong); border-radius: var(--radius); background: var(--surface); flex: 1; max-width: 440px; color: var(--text-3); }
  .search:focus-within { border-color: var(--accent); box-shadow: 0 0 0 3px var(--accent-soft); }
  .search input { border: 0; outline: 0; background: none; flex: 1; min-width: 0; color: var(--text); }

  .list { overflow: hidden; }
  .head, .row { display: grid; grid-template-columns: 36px 1fr 110px 72px 64px; align-items: center; }
  .head { height: 38px; border-bottom: 1px solid var(--line); font-size: 12px; background: var(--surface-2); }
  .head .bulk { grid-column: 2 / -1; display: flex; gap: 8px; align-items: center; }
  .sel { display: grid; place-items: center; }
  .col { padding: 0 12px; }
  .num { text-align: right; font-variant-numeric: tabular-nums; }
  .graph, .graph-h { display: flex; justify-content: flex-end; }

  .row { position: relative; min-height: 64px; border-bottom: 1px solid var(--line); background: var(--surface); transition: background 160ms var(--ease); }
  .row::before { content: ''; position: absolute; left: 0; top: 10px; bottom: 10px; width: 3px; border-radius: 0 2px 2px 0; background: var(--lvl); }
  .row:last-child { border-bottom: 0; }
  .row.focused { background: #fafaf7; }
  .row.checked { background: var(--accent-soft); }
  .row.fresh { animation: pulse 1600ms var(--ease); }
  @keyframes pulse { 0% { background: #fff6dc; } 100% { background: var(--surface); } }
  .main { padding: 10px 12px 10px 4px; min-width: 0; display: block; }
  .title { display: flex; gap: 8px; align-items: baseline; min-width: 0; }
  .type { font-weight: 650; white-space: nowrap; }
  .value { color: var(--text-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .main:hover .type { text-decoration: underline; text-underline-offset: 3px; }
  .meta { display: flex; gap: 8px; align-items: center; margin-top: 4px; font-size: 12.5px; min-width: 0; white-space: nowrap; }
  .short { font-weight: 600; color: var(--text-2); font-size: 12px; }
  .culprit { color: var(--text-2); overflow: hidden; text-overflow: ellipsis; min-width: 0; max-width: 46%; font-size: 12px; }
  .count { font-weight: 600; }
  .more { padding: 12px; text-align: center; border-top: 1px solid var(--line); }
  .hints { font-size: 12px; margin-top: 12px; display: flex; gap: 6px; align-items: center; flex-wrap: wrap; }

  @media (max-width: 960px) {
    .strip { grid-template-columns: 1fr 1fr 1fr; }
    .head, .row { grid-template-columns: 36px 1fr 64px 56px; }
    .graph, .graph-h { display: none; }
  }
</style>
