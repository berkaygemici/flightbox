<script lang="ts">
  import { api, type Project, type Release } from '../lib/api';
  import { ago, compact, percent } from '../lib/format';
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
    if (v === null || v === undefined) return '';
    if (v < 98) return 'bad';
    if (v < 99.5) return 'warn';
    return 'good';
  }
</script>

<h1 class="page">Releases</h1>
{#if error}
  <div class="empty">{error}</div>
{:else if !releases}
  <div class="empty"><div class="spin" style="margin:0 auto"></div></div>
{:else if !releases.length}
  <div class="empty card">No releases yet. They appear with the first event that names one, or with <code>sentry-cli releases new</code>.</div>
{:else}
  <div class="card table">
    <div class="tr th">
      <div>Version</div><div class="n">Crash-free sessions</div><div class="n">Crash-free players</div><div class="n">Sessions</div><div class="n">New issues</div><div>Last event</div>
    </div>
    {#each releases as r (r.version)}
      {@const h = health(r)}
      <div class="tr">
        <div class="ver">
          <a href="{base}/issues?query={encodeURIComponent(`release:"${r.version}"`)}&tab=all" use:link class="mono">{r.version}</a>
          <div class="faint sub">
            {r.dateReleased ? `released ${ago(r.dateReleased)}` : `created ${ago(r.dateCreated)}`}
            {#if r.lastDeploy} · deployed to {r.lastDeploy.environment}{/if}
            {#if r.commitCount} · {r.commitCount} commits{/if}
          </div>
        </div>
        <div class="n"><span class="rate {tone(h?.crash_free_sessions)}">{percent(h?.crash_free_sessions)}</span></div>
        <div class="n"><span class="rate {tone(h?.crash_free_users)}">{percent(h?.crash_free_users)}</span></div>
        <div class="n">{h ? compact(h.sessions) : '—'}{#if h?.crashed}<span class="crashed"> · {h.crashed} crashed</span>{/if}</div>
        <div class="n">{r.newGroups}</div>
        <div class="faint">{ago(r.lastEvent)}</div>
      </div>
    {/each}
  </div>
{/if}

<style>
  .page { font-size: 20px; margin-bottom: 14px; }
  .table { overflow: hidden; }
  .tr { display: grid; grid-template-columns: minmax(0, 2fr) 1fr 1fr 1fr 0.8fr 0.9fr; gap: 12px; align-items: center; padding: 10px 16px; border-bottom: 1px solid var(--line); }
  .tr:last-child { border-bottom: 0; }
  .th { font-size: 12px; color: var(--text-2); background: var(--surface-2); padding-top: 8px; padding-bottom: 8px; }
  .n { text-align: right; font-variant-numeric: tabular-nums; }
  .ver a { font-weight: 600; }
  .ver a:hover { text-decoration: underline; }
  .sub { font-size: 12px; margin-top: 2px; }
  .rate { font-weight: 650; }
  .rate.good { color: var(--ok); }
  .rate.warn { color: var(--warning); }
  .rate.bad { color: var(--fatal); }
  .crashed { color: var(--fatal); font-size: 12px; }
</style>
