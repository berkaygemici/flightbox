<script lang="ts">
  import { api, type Project, type Release } from '../lib/api';
  import { ago, compact, percent } from '../lib/format';
  import Icon from '../lib/Icon.svelte';
  import { link } from '../lib/router.svelte';

  let { project }: { project: Project } = $props();
  const base = $derived(`/${project.organization.slug}/${project.slug}`);
  let releases = $state<Release[] | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    api
      .get<Release[]>(`/projects/${project.organization.slug}/${project.slug}/releases/?statsPeriod=90d`)
      .then((r) => (releases = r))
      .catch((e) => (error = String(e)));
  });

  const health = (r: Release) => r.projects.find((p) => p.slug === project.slug)?.healthData;
  function tone(v: number | null | undefined) {
    if (v === null || v === undefined) return 'none';
    if (v < 98) return 'bad';
    if (v < 99.5) return 'warn';
    return 'good';
  }
  // The meter magnifies the part that matters: 90% → empty, 100% → full.
  const meter = (v: number | null | undefined) => (v === null || v === undefined ? 0 : Math.max(2, Math.min(100, (v - 90) * 10)));
</script>

<header class="head">
  <div>
    <h1>Releases</h1>
    <p class="faint">Crash-free rates per build, from the SDK's sessions. Last 90 days.</p>
  </div>
</header>

{#if error}
  <div class="empty"><strong>Could not load releases</strong>{error}</div>
{:else if !releases}
  <div class="empty"><div class="spin"></div></div>
{:else if !releases.length}
  <div class="empty panel">
    <strong>No releases yet</strong>
    They appear with the first event that names one, or with <code>sentry-cli releases new</code>.
  </div>
{:else}
  <div class="panel table">
    <div class="tr th">
      <div>Version</div><div>Crash-free sessions</div><div>Crash-free players</div><div class="n">Sessions</div><div class="n">New issues</div><div class="n">Last event</div>
    </div>
    {#each releases as r, i (r.version)}
      {@const h = health(r)}
      <div class="tr" class:latest={i === 0}>
        <div class="ver">
          <span class="ic"><Icon name="releases" size={15} /></span>
          <div class="ver-t">
            <a href="{base}/issues?query={encodeURIComponent(`release:"${r.version}"`)}&tab=all" use:link class="vname">{r.shortVersion || r.version}</a>
            <div class="sub">
              <span class="mono">{r.version}</span>
              <span>· {r.dateReleased ? `released ${ago(r.dateReleased)}` : `created ${ago(r.dateCreated)}`}</span>
              {#if r.lastDeploy}<span class="dep">deployed to {r.lastDeploy.environment}</span>{/if}
              {#if r.commitCount}<span>· {r.commitCount} commits</span>{/if}
            </div>
          </div>
        </div>
        {#each [h?.crash_free_sessions, h?.crash_free_users] as v}
          <div class="rate {tone(v)}">
            <span class="pct">{percent(v, 2)}</span>
            <span class="meter"><span class="m-fill" style:width="{meter(v)}%"></span></span>
          </div>
        {/each}
        <div class="n">
          {h ? compact(h.sessions) : '—'}
          {#if h?.crashed}<div class="crashed">{h.crashed} crashed</div>{/if}
        </div>
        <div class="n">{#if r.newGroups}<span class="newg">{r.newGroups}</span>{:else}<span class="faint">0</span>{/if}</div>
        <div class="n faint">{ago(r.lastEvent)}</div>
      </div>
    {/each}
  </div>
{/if}

<style>
  .head { margin-bottom: 22px; }
  h1 { font-size: 26px; letter-spacing: -0.025em; margin-bottom: 6px; }
  .table { overflow: hidden; }
  .tr { display: grid; grid-template-columns: minmax(0, 2.2fr) 1.1fr 1.1fr 0.7fr 0.7fr 0.8fr; gap: 20px; align-items: center; padding: 14px 20px; border-bottom: 1px solid var(--line); }
  .tr:last-child { border-bottom: 0; }
  .th { padding-top: 10px; padding-bottom: 10px; font-size: 11.5px; font-weight: 600; letter-spacing: 0.05em; text-transform: uppercase; color: var(--ink-3); background: var(--sunk); }
  .n { text-align: right; font: 500 13.5px var(--mono); font-variant-numeric: tabular-nums; }
  .ver { display: flex; gap: 12px; align-items: center; min-width: 0; }
  .ic { width: 32px; height: 32px; border-radius: 8px; display: grid; place-items: center; background: var(--sunk); box-shadow: inset 0 0 0 1px var(--line); color: var(--ink-2); flex-shrink: 0; }
  .latest .ic { background: var(--ink); color: #fff; box-shadow: none; }
  .ver-t { min-width: 0; }
  .vname { font: 600 15px var(--mono); letter-spacing: -0.02em; }
  .vname:hover { text-decoration: underline; text-underline-offset: 3px; text-decoration-color: var(--ink-4); }
  .sub { display: flex; gap: 6px; flex-wrap: wrap; font-size: 12px; color: var(--ink-3); margin-top: 3px; }
  .sub .mono { font-size: 11.5px; }
  .dep { color: var(--good); font-weight: 500; }
  .rate { display: flex; flex-direction: column; gap: 6px; }
  .pct { font: 600 15px var(--mono); font-variant-numeric: tabular-nums; }
  .meter { height: 5px; border-radius: 3px; background: var(--sunk); box-shadow: inset 0 0 0 1px var(--line); overflow: hidden; max-width: 160px; }
  .m-fill { display: block; height: 100%; border-radius: 3px; transition: width 600ms var(--ease); }
  .good .pct { color: var(--good); } .good .m-fill { background: var(--good); }
  .warn .pct { color: var(--warning); } .warn .m-fill { background: var(--warning); }
  .bad .pct { color: var(--crash); } .bad .m-fill { background: var(--crash); }
  .none .pct { color: var(--ink-4); }
  .crashed { color: var(--crash); font-size: 11.5px; margin-top: 2px; }
  .newg { color: var(--new); font-weight: 600; }
</style>
