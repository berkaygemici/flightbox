<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { flip } from 'svelte/animate';
  import { fly, fade } from 'svelte/transition';
  import { api, type Issue, type Overview, type Project } from '../lib/api';
  import { ago, compact, percent, shortCulprit, splitTitle, shortType } from '../lib/format';
  import Icon from '../lib/Icon.svelte';
  import { link, router } from '../lib/router.svelte';
  import Sparkline from '../lib/Sparkline.svelte';
  import TimeChart from '../lib/TimeChart.svelte';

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
    { key: 'user', label: 'Players' },
    { key: 'new', label: 'First seen' },
  ];

  const tab = $derived(router.query.get('tab') ?? 'unresolved');
  const search = $derived(router.query.get('query') ?? '');
  const env = $derived(router.query.get('environment') ?? '');
  const period = $derived(router.query.get('statsPeriod') ?? '14d');
  const sort = $derived(router.query.get('sort') ?? 'date');
  const trend = $derived(period === '24h' ? '24h' : '14d');

  let issues = $state<Issue[]>([]);
  let next = $state<string | null>(null);
  let loading = $state(true);
  let error = $state<string | null>(null);
  let overview = $state<Overview | null>(null);
  let environments = $state<string[]>([]);
  let selected = $state<Set<string>>(new Set());
  let cursor = $state(-1);
  let searchText = $state('');
  let searchEl: HTMLInputElement | undefined = $state();
  let refreshedAt = $state(Date.now());
  let now = $state(Date.now());
  /** Issues that just appeared or changed in a refresh, briefly highlighted. */
  let fresh = $state<Set<string>>(new Set());
  let known = new Map<string, string>();

  function listUrl(cursorParam?: string) {
    const t = TABS.find((x) => x.key === tab) ?? TABS[0];
    const q = [t.q, search].filter(Boolean).join(' ');
    const p = new URLSearchParams({ query: q, statsPeriod: period, groupStatsPeriod: trend, sort, limit: '50' });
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
      refreshedAt = Date.now();
      if (changed.size) {
        fresh = changed;
        setTimeout(() => (fresh = new Set()), 2000);
      }
      cursor = Math.min(cursor, issues.length - 1);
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
    const p = new URLSearchParams({ statsPeriod: period });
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
    void [env, period, apiBase];
    loadOverview();
  });

  let timer: ReturnType<typeof setInterval>;
  let clock: ReturnType<typeof setInterval>;
  onMount(async () => {
    environments = (await api.get<{ name: string }[]>(`${apiBase}/environments/`).catch(() => [])).map((e) => e.name);
    timer = setInterval(() => {
      if (document.visibilityState === 'visible') {
        load({ quiet: true });
        loadOverview();
      }
    }, 20_000);
    clock = setInterval(() => (now = Date.now()), 5_000);
  });
  onDestroy(() => {
    clearInterval(timer);
    clearInterval(clock);
  });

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
      case 'j': case 'ArrowDown': e.preventDefault(); cursor = Math.min(issues.length - 1, cursor + 1); scrollToCursor(); break;
      case 'k': case 'ArrowUp': e.preventDefault(); cursor = Math.max(0, cursor - 1); scrollToCursor(); break;
      case 'Enter': case 'o': if (issues[cursor]) router.go(`${base}/issues/${issues[cursor].id}`); break;
      case 'x': if (issues[cursor]) toggle(issues[cursor].id); break;
      case 'r': bulk({ status: 'resolved' }, focusedIds()); break;
      case 'i': bulk({ status: 'ignored', substatus: 'archived_until_escalating' }, focusedIds()); break;
      case 'u': bulk({ status: 'unresolved' }, focusedIds()); break;
      case 'Escape': selected = new Set(); break;
      case '/': e.preventDefault(); searchEl?.focus(); break;
      default: return;
    }
  }

  function scrollToCursor() {
    document.querySelector(`[data-row="${cursor}"]`)?.scrollIntoView({ block: 'nearest' });
  }

  const sum = (pts: [number, number][] | undefined) => (pts ?? []).reduce((a, p) => a + p[1], 0);
  const latestHealth = $derived(overview?.releases.find((r) => r.health.sessions > 0) ?? null);
  const periodLabel = $derived(({ '24h': 'last 24 hours', '7d': 'last 7 days', '14d': 'last 14 days', '30d': 'last 30 days', '90d': 'last 90 days' } as Record<string, string>)[period] ?? period);
  const bucket = $derived(period === '24h' ? 3600 : 86400);
  const allChecked = $derived(issues.length > 0 && selected.size === issues.length);
  const since = $derived(Math.max(0, Math.round((now - refreshedAt) / 1000)));
</script>

<svelte:window onkeydown={onKey} />

<header class="head">
  <div>
    <h1>Issues</h1>
    <p class="live"><span class="dot"></span>Live · updated {since < 10 ? 'just now' : `${since}s ago`}</p>
  </div>
  <div class="head-ctl">
    <select class="input env" value={env} onchange={(e) => router.setQuery({ environment: (e.target as HTMLSelectElement).value || null })} aria-label="Environment">
      <option value="">All environments</option>
      {#each environments as e}<option value={e}>{e}</option>{/each}
    </select>
    <div class="seg" role="radiogroup" aria-label="Period">
      {#each PERIODS as p}
        <button role="radio" aria-checked={period === p} class:on={period === p} onclick={() => router.setQuery({ statsPeriod: p === '14d' ? null : p })}>{p}</button>
      {/each}
    </div>
  </div>
</header>

<section class="pulse panel">
  <div class="figs">
    <div class="fig">
      <div class="eyebrow">Events</div>
      <div class="val">{overview ? compact(sum(overview.events)) : '—'}</div>
      <div class="sub">{periodLabel}</div>
    </div>
    <div class="fig">
      <div class="eyebrow">Crashes</div>
      <div class="val" class:bad={sum(overview?.crashes) > 0}>{overview ? compact(sum(overview.crashes)) : '—'}</div>
      <div class="sub">native and fatal</div>
    </div>
    <div class="fig">
      <div class="eyebrow">Crash-free</div>
      <div class="val" class:bad={(latestHealth?.health.crash_free_sessions ?? 100) < 99} class:good={(latestHealth?.health.crash_free_sessions ?? 0) >= 99.5}>
        {latestHealth ? percent(latestHealth.health.crash_free_sessions, 1) : '—'}
      </div>
      <div class="sub" title={latestHealth?.version}>{latestHealth ? `sessions · ${latestHealth.version.split('@').pop()}` : 'no sessions yet'}</div>
    </div>
    <div class="fig">
      <div class="eyebrow">New issues</div>
      <div class="val" class:new={(overview?.newIssues ?? 0) > 0}>{overview ? overview.newIssues : '—'}</div>
      <div class="sub">first seen in period</div>
    </div>
    <div class="fig">
      <div class="eyebrow">Regressions</div>
      <div class="val" class:reg={(overview?.regressions ?? 0) > 0}>{overview ? overview.regressions : '—'}</div>
      <div class="sub">resolved, came back</div>
    </div>
    <div class="fig">
      <div class="eyebrow">Players hit</div>
      <div class="val">{overview ? compact(overview.usersAffected) : '—'}</div>
      <div class="sub">distinct players</div>
    </div>
  </div>
  <div class="chart">
    <div class="legend"><span class="sw ev"></span>Events <span class="sw cr"></span>Crashes</div>
    {#if overview}
      <TimeChart events={overview.events} crashes={overview.crashes} {bucket} height={150} />
    {:else}<div class="chart-ph"></div>{/if}
  </div>
</section>

<section class="bar">
  <div class="tabs" role="tablist">
    {#each TABS as t (t.key)}
      <button role="tab" aria-selected={tab === t.key} class:on={tab === t.key} onclick={() => router.setQuery({ tab: t.key === 'unresolved' ? null : t.key })}>
        {t.label}
        {#if t.key === 'unresolved' && overview}<span class="count">{overview.unresolvedIssues}</span>{/if}
      </button>
    {/each}
  </div>
  <div class="tools">
    <form class="search" onsubmit={(e) => { e.preventDefault(); router.setQuery({ query: searchText.trim() || null }); }}>
      <Icon name="search" size={15} />
      <input bind:this={searchEl} bind:value={searchText} placeholder="Search issues, or filter: release:1.2 os.name:Windows level:fatal" aria-label="Search issues" />
      {#if search}
        <button type="button" class="clear" aria-label="Clear search" onclick={() => router.setQuery({ query: null })}><Icon name="x" size={13} /></button>
      {:else}<span class="kbd">/</span>{/if}
    </form>
    <label class="sort">
      <span class="faint">Sort</span>
      <select class="input" value={sort} onchange={(e) => router.setQuery({ sort: (e.target as HTMLSelectElement).value })} aria-label="Sort">
        {#each SORTS as s}<option value={s.key}>{s.label}</option>{/each}
      </select>
    </label>
  </div>
</section>

<section class="list panel">
  <div class="lhead">
    <div class="chk"><input type="checkbox" aria-label="Select all" checked={allChecked}
      onchange={(e) => (selected = (e.target as HTMLInputElement).checked ? new Set(issues.map((i) => i.id)) : new Set())} /></div>
    <div>Issue</div>
    <div class="r">{trend === '24h' ? 'Last 24h' : 'Last 14 days'}</div>
    <div class="r">Events</div>
    <div class="r">Players</div>
    <div class="r">Last seen</div>
  </div>

  {#if loading && !issues.length}
    <div class="empty"><div class="spin"></div></div>
  {:else if error}
    <div class="empty"><strong>Could not load issues</strong>{error}</div>
  {:else if !issues.length}
    <div class="empty">
      {#if tab === 'unresolved' && !search}
        <div class="calm"><Icon name="check" size={20} stroke={2} /></div>
        <strong>All clear</strong>
        No unresolved issues. New errors show up here within seconds.
      {:else}<strong>No issues match</strong>Try another tab, period or search.{/if}
    </div>
  {:else}
    {#each issues as issue, i (issue.id)}
      {@const t = splitTitle(issue.title, issue.metadata?.type)}
      <div
        class="row lvl-{issue.level}"
        class:cur={i === cursor}
        class:fresh={fresh.has(issue.id)}
        class:sel={selected.has(issue.id)}
        class:crash={issue.isCrash}
        data-row={i}
        animate:flip={{ duration: 260 }}
        in:fly={{ y: -8, duration: 260 }}
        out:fly={{ x: 40, duration: 220 }}
        onmousemove={() => (cursor = i)}
        role="presentation"
      >
        <div class="chk"><input type="checkbox" checked={selected.has(issue.id)} onchange={() => toggle(issue.id)} aria-label="Select {issue.shortId}" /></div>
        <a class="main" href="{base}/issues/{issue.id}" use:link>
          <div class="title">
            <span class="glyph" title={issue.level}></span>
            {#if t.type}<span class="type">{shortType(t.type)}</span>{/if}
            <span class="value">{t.value}</span>
          </div>
          <div class="meta">
            {#if issue.isCrash}<span class="pill crash">Crash</span>{/if}
            {#if issue.substatus === 'regressed'}<span class="pill regressed">Regressed</span>{/if}
            {#if issue.substatus === 'escalating'}<span class="pill escalating">Escalating</span>{/if}
            {#if issue.substatus === 'new'}<span class="pill new">New</span>{/if}
            {#if issue.status === 'resolved'}<span class="pill good">Resolved</span>{/if}
            {#if issue.status === 'ignored'}<span class="pill plain">Ignored</span>{/if}
            <span class="sid">{issue.shortId}</span>
            {#if issue.culprit}<span class="culprit" title={issue.culprit}>{shortCulprit(issue.culprit)}</span>{/if}
            {#if issue.lastRelease}<span class="rel">{issue.lastRelease.version.split('@').pop()}</span>{/if}
          </div>
        </a>
        <div class="r trend"><Sparkline points={issue.stats[trend] ?? []} width={120} height={26} tone={issue.isCrash ? 'crash' : 'ink'} /></div>
        <div class="r n strong">{compact(issue.count)}</div>
        <div class="r n">{compact(issue.userCount)}</div>
        <div class="r seen">
          <span>{ago(issue.lastSeen, now)}</span>
          <span class="faint">age {ago(issue.firstSeen, now).replace(' ago', '')}</span>
        </div>
      </div>
    {/each}
    {#if next}
      <div class="more"><button class="btn sm" onclick={loadMore}>Load more</button></div>
    {/if}
  {/if}
</section>

<footer class="keys">
  <span><span class="kbd">j</span><span class="kbd">k</span> move</span>
  <span><span class="kbd">↵</span> open</span>
  <span><span class="kbd">x</span> select</span>
  <span><span class="kbd">r</span> resolve</span>
  <span><span class="kbd">i</span> ignore</span>
  <span><span class="kbd">u</span> unresolve</span>
  <span><span class="kbd">/</span> search</span>
</footer>

{#if selected.size}
  <div class="dock" transition:fly={{ y: 24, duration: 200 }}>
    <span class="dock-n">{selected.size} selected</span>
    <span class="dock-sep"></span>
    <button onclick={() => bulk({ status: 'resolved' })}><Icon name="check" size={14} /> Resolve</button>
    <button onclick={() => bulk({ status: 'resolvedInNextRelease' })}>Next release</button>
    <button onclick={() => bulk({ status: 'ignored', substatus: 'archived_until_escalating' })}><Icon name="eye-off" size={14} /> Ignore</button>
    {#if tab !== 'unresolved'}<button onclick={() => bulk({ status: 'unresolved' })}><Icon name="undo" size={14} /> Unresolve</button>{/if}
    <button disabled={selected.size < 2} onclick={() => bulk({ merge: 1 })}>Merge</button>
    <span class="dock-sep"></span>
    <button class="x" aria-label="Clear selection" onclick={() => (selected = new Set())} transition:fade><Icon name="x" size={14} /></button>
  </div>
{/if}

<style>
  .head { display: flex; align-items: flex-end; justify-content: space-between; gap: 20px; margin-bottom: 20px; flex-wrap: wrap; }
  h1 { font-size: 26px; letter-spacing: -0.025em; line-height: 1.15; }
  .live { display: flex; align-items: center; gap: 7px; margin-top: 6px; font-size: 12.5px; color: var(--ink-3); }
  .dot { width: 7px; height: 7px; border-radius: 50%; background: var(--signal); box-shadow: 0 0 0 0 rgba(255, 79, 0, 0.5); animation: beat 2.4s var(--ease) infinite; }
  @keyframes beat { 0% { box-shadow: 0 0 0 0 rgba(255, 79, 0, 0.45); } 70%, 100% { box-shadow: 0 0 0 7px rgba(255, 79, 0, 0); } }
  .head-ctl { display: flex; gap: 10px; align-items: center; }
  .env { width: 180px; }
  .seg { display: flex; padding: 3px; gap: 2px; background: var(--sunk); border: 1px solid var(--line); border-radius: 9px; }
  .seg button { all: unset; height: 26px; padding: 0 10px; border-radius: 6px; font: 500 12.5px var(--mono); color: var(--ink-3); cursor: pointer; transition: color 120ms var(--ease), background 120ms var(--ease); }
  .seg button:hover { color: var(--ink); }
  .seg button.on { background: var(--canvas); color: var(--ink); box-shadow: 0 0 0 1px var(--line-2), 0 1px 2px rgba(18, 19, 22, 0.06); }

  .pulse { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1.25fr); margin-bottom: 26px; overflow: hidden; }
  .figs { display: grid; grid-template-columns: repeat(3, 1fr); border-right: 1px solid var(--line); }
  .fig { padding: 16px 20px 15px; border-bottom: 1px solid var(--line); min-width: 0; }
  .fig:nth-child(3n + 1), .fig:nth-child(3n + 2) { border-right: 1px solid var(--line); }
  .fig:nth-last-child(-n + 3) { border-bottom: 0; }
  .val { font: 600 28px/1.1 var(--mono); letter-spacing: -0.04em; margin: 8px 0 4px; font-variant-numeric: tabular-nums; transition: color 300ms var(--ease); }
  .val.bad { color: var(--crash); }
  .val.good { color: var(--good); }
  .val.new { color: var(--new); }
  .val.reg { color: var(--regressed); }
  .sub { font-size: 12px; color: var(--ink-3); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .chart { padding: 16px 20px 12px 22px; display: flex; flex-direction: column; min-width: 0; }
  .legend { display: flex; align-items: center; gap: 7px; font-size: 12px; color: var(--ink-3); margin-bottom: 14px; }
  .legend .sw { width: 8px; height: 8px; border-radius: 2px; margin-left: 6px; }
  .legend .sw:first-child { margin-left: 0; }
  .sw.ev { background: #2c2e33; }
  .sw.cr { background: var(--crash); }
  .chart-ph { height: 150px; }

  .bar { display: flex; align-items: flex-end; justify-content: space-between; gap: 20px; border-bottom: 1px solid var(--line); margin-bottom: 14px; flex-wrap: wrap; }
  .tabs { display: flex; gap: 2px; margin-bottom: -1px; }
  .tabs button {
    all: unset; display: flex; align-items: center; gap: 7px; padding: 9px 11px 11px; cursor: pointer; color: var(--ink-3);
    font-weight: 500; border-bottom: 2px solid transparent; transition: color 120ms var(--ease), border-color 160ms var(--ease);
  }
  .tabs button:hover { color: var(--ink); }
  .tabs button.on { color: var(--ink); border-bottom-color: var(--ink); }
  .count { font: 600 11px/18px var(--mono); padding: 0 6px; border-radius: 9px; background: var(--sunk); color: var(--ink-2); box-shadow: inset 0 0 0 1px var(--line); }
  .tools { display: flex; gap: 10px; align-items: center; padding-bottom: 10px; flex: 1; justify-content: flex-end; min-width: 320px; }
  .search {
    display: flex; align-items: center; gap: 9px; height: 34px; padding: 0 9px 0 11px; flex: 1; max-width: 520px;
    border: 1px solid var(--line-2); border-radius: var(--r); background: var(--canvas); color: var(--ink-3);
    transition: border-color 120ms var(--ease), box-shadow 120ms var(--ease);
  }
  .search:focus-within { border-color: var(--ink-2); box-shadow: 0 0 0 3px rgba(18, 19, 22, 0.07); }
  .search input { border: 0; outline: 0; background: none; flex: 1; min-width: 0; color: var(--ink); }
  .search input::placeholder { color: var(--ink-4); }
  .clear { all: unset; display: grid; place-items: center; width: 20px; height: 20px; border-radius: 5px; cursor: pointer; }
  .clear:hover { background: var(--hover); color: var(--ink); }
  .sort { display: flex; align-items: center; gap: 8px; font-size: 13px; }
  .sort select { width: 132px; }

  .list { overflow: hidden; }
  .lhead, .row { display: grid; grid-template-columns: 44px minmax(0, 1fr) 140px 84px 76px 104px; align-items: center; }
  .lhead { height: 36px; font-size: 11.5px; font-weight: 600; letter-spacing: 0.05em; text-transform: uppercase; color: var(--ink-3); border-bottom: 1px solid var(--line); background: var(--sunk); }
  .r { text-align: right; padding-right: 20px; }
  .chk { display: grid; place-items: center; }
  .n { font: 500 13.5px var(--mono); font-variant-numeric: tabular-nums; color: var(--ink-2); }
  .n.strong { color: var(--ink); font-weight: 600; }

  .row { position: relative; min-height: 66px; border-bottom: 1px solid var(--line); background: var(--canvas); transition: background 140ms var(--ease); }
  .row:last-of-type { border-bottom: 0; }
  .row::before { content: ''; position: absolute; left: 0; top: 0; bottom: 0; width: 2px; background: transparent; transition: background 140ms var(--ease); }
  .row.cur { background: #fafaf8; }
  .row.cur::before { background: var(--ink); }
  .row.sel { background: #f4f6fb; }
  .row.fresh { animation: arrive 2s var(--ease); }
  @keyframes arrive { 0% { background: #fff1e8; } 100% { background: var(--canvas); } }
  .row .chk input { opacity: 0.55; transition: opacity 120ms var(--ease); }
  .row.cur .chk input, .row.sel .chk input { opacity: 1; }

  .main { padding: 12px 16px 12px 0; min-width: 0; display: block; }
  .title { display: flex; gap: 8px; align-items: baseline; min-width: 0; font-size: 14.5px; }
  .glyph { width: 8px; height: 8px; border-radius: 2px; background: var(--lvl, var(--ink-4)); flex-shrink: 0; align-self: center; }
  .type { font-weight: 600; white-space: nowrap; color: var(--ink); }
  .value { color: var(--ink-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .main:hover .type { text-decoration: underline; text-decoration-color: var(--ink-4); text-underline-offset: 3px; }
  .meta { display: flex; gap: 10px; align-items: center; margin-top: 6px; padding-left: 16px; font-size: 12.5px; min-width: 0; white-space: nowrap; color: var(--ink-3); }
  .sid { font: 500 12px var(--mono); color: var(--ink-2); }
  .culprit { font: 12px var(--mono); overflow: hidden; text-overflow: ellipsis; min-width: 0; }
  .rel { font: 11.5px var(--mono); padding: 1px 6px; border-radius: 4px; background: var(--sunk); box-shadow: inset 0 0 0 1px var(--line); color: var(--ink-2); }
  .trend { display: flex; justify-content: flex-end; }
  .seen { display: flex; flex-direction: column; font-size: 12.5px; line-height: 1.35; color: var(--ink-2); }
  .seen .faint { font-size: 11.5px; }
  .more { padding: 12px; text-align: center; border-top: 1px solid var(--line); }
  .calm { width: 40px; height: 40px; margin: 0 auto 12px; border-radius: 50%; display: grid; place-items: center; background: var(--good-bg); color: var(--good); }

  .keys { display: flex; gap: 16px; flex-wrap: wrap; margin-top: 14px; font-size: 12px; color: var(--ink-3); }
  .keys > span { display: inline-flex; align-items: center; gap: 4px; }

  .dock {
    position: fixed; left: calc(50% + 116px); bottom: 24px; transform: translateX(-50%); z-index: 40; display: flex; align-items: center; gap: 2px;
    padding: 6px; background: var(--ink); color: #fff; border-radius: 12px; box-shadow: 0 12px 40px -8px rgba(18, 19, 22, 0.45);
  }
  .dock button { all: unset; display: inline-flex; align-items: center; gap: 6px; height: 30px; padding: 0 11px; border-radius: 7px; font-size: 13px; font-weight: 500; cursor: pointer; color: #e9eaee; }
  .dock button:hover { background: rgba(255, 255, 255, 0.1); color: #fff; }
  .dock button[disabled] { opacity: 0.35; pointer-events: none; }
  .dock .x { padding: 0 8px; }
  .dock-n { padding: 0 10px 0 8px; font-size: 13px; font-weight: 600; }
  .dock-sep { width: 1px; height: 18px; background: rgba(255, 255, 255, 0.16); margin: 0 4px; }

  @media (max-width: 1180px) {
    .pulse { grid-template-columns: 1fr; }
    .figs { border-right: 0; border-bottom: 1px solid var(--line); }
  }
  @media (max-width: 900px) {
    .lhead, .row { grid-template-columns: 40px minmax(0, 1fr) 70px 64px; }
    .trend, .seen, .lhead > :nth-child(3), .lhead > :nth-child(6) { display: none; }
    .dock { left: 50%; }
    .figs { grid-template-columns: repeat(2, 1fr); }
  }
</style>
