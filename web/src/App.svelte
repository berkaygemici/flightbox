<script lang="ts">
  import { onMount } from 'svelte';
  import { setUnauthorizedHandler } from './lib/api';
  import { link, router } from './lib/router.svelte';
  import { session } from './lib/session.svelte';
  import Login from './routes/Login.svelte';
  import Issues from './routes/Issues.svelte';
  import IssueDetail from './routes/IssueDetail.svelte';
  import Releases from './routes/Releases.svelte';
  import Settings from './routes/Settings.svelte';

  let error = $state<string | null>(null);

  onMount(async () => {
    setUnauthorizedHandler(() => {
      session.user = null;
      if (router.route.name !== 'login') router.go(`/login?next=${encodeURIComponent(location.pathname + location.search)}`, { replace: true });
    });
    try {
      const ok = await session.load();
      if (!ok && router.route.name !== 'login') router.go(`/login?next=${encodeURIComponent(location.pathname + location.search)}`, { replace: true });
    } catch (e) {
      error = String(e);
    }
  });

  // `/` goes to the first project's issues.
  $effect(() => {
    if (router.route.name === 'home' && session.user && session.projects.length) {
      const p = session.projects[0];
      router.go(`/${p.organization.slug}/${p.slug}/issues`, { replace: true });
    }
  });

  const current = $derived.by(() => {
    const r = router.route;
    if ('org' in r) return session.projects.find((p) => p.organization.slug === r.org && p.slug === r.project) ?? null;
    return null;
  });
  const base = $derived(current ? `/${current.organization.slug}/${current.slug}` : '');
  const section = $derived(router.route.name === 'issue' ? 'issues' : router.route.name);

  let menuOpen = $state(false);
</script>

{#if error}
  <div class="empty">Could not reach the server: {error}</div>
{:else if router.route.name === 'login'}
  <Login />
{:else if !session.ready}
  <div class="boot"><div class="spin"></div></div>
{:else if session.user}
  <header class="top">
    <a class="brand" href="/" use:link aria-label="flightbox">
      <svg width="20" height="20" viewBox="0 0 16 16" aria-hidden="true"><rect x="1" y="1" width="14" height="14" rx="3.5" fill="#202733" /><path d="M4.2 9.6l2.2-3.1 2.1 2 2.4-3.2" stroke="#ff6a3d" stroke-width="1.6" fill="none" stroke-linecap="round" stroke-linejoin="round" /></svg>
      <span>flightbox</span>
    </a>
    {#if current}
      <div class="project">
        <button class="proj-btn" onclick={() => (menuOpen = !menuOpen)} aria-haspopup="listbox" aria-expanded={menuOpen}>
          <span class="org">{current.organization.slug}</span><span class="sep">/</span><strong>{current.name}</strong>
          <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M2 4l3 3 3-3" stroke="currentColor" fill="none" stroke-width="1.4" /></svg>
        </button>
        {#if menuOpen}
          <div class="menu card" role="listbox">
            {#each session.projects as p (p.id)}
              <a href="/{p.organization.slug}/{p.slug}/issues" use:link onclick={() => (menuOpen = false)} class:active={p.id === current.id}>{p.organization.slug} / {p.name}</a>
            {/each}
          </div>
        {/if}
      </div>
      <nav>
        <a href="{base}/issues" use:link class:active={section === 'issues'}>Issues</a>
        <a href="{base}/releases" use:link class:active={section === 'releases'}>Releases</a>
        <a href="{base}/settings" use:link class:active={section === 'settings'}>Settings</a>
      </nav>
    {/if}
    <div class="spacer"></div>
    <div class="user">
      <span class="faint">{session.user.email}</span>
      <button class="btn small" onclick={async () => { await session.logout(); router.go('/login'); }}>Sign out</button>
    </div>
  </header>

  <main>
    {#if router.route.name === 'issues' && current}
      {#key base}<Issues project={current} />{/key}
    {:else if router.route.name === 'issue' && current}
      {#key router.route.id}<IssueDetail project={current} issueId={router.route.id} />{/key}
    {:else if router.route.name === 'releases' && current}
      <Releases project={current} />
    {:else if router.route.name === 'settings' && current}
      <Settings project={current} tab={router.route.tab} />
    {:else if router.route.name === 'home'}
      {#if !session.projects.length}<div class="empty">No projects yet. Create one with <code>flightbox init</code>.</div>{/if}
    {:else}
      <div class="empty">Nothing here. <a href="/" use:link class="lnk">Back to issues</a></div>
    {/if}
  </main>
{/if}

<svelte:window onclick={(e) => { if (menuOpen && !(e.target as HTMLElement).closest('.project')) menuOpen = false; }} />

<style>
  .boot { display: grid; place-items: center; height: 100vh; }
  .top {
    position: sticky; top: 0; z-index: 20; display: flex; align-items: center; gap: 18px; height: 52px; padding: 0 20px;
    background: rgba(246, 246, 243, 0.86); backdrop-filter: saturate(1.4) blur(10px); border-bottom: 1px solid var(--line);
  }
  .brand { display: flex; align-items: center; gap: 8px; font-weight: 650; letter-spacing: -0.02em; }
  .project { position: relative; }
  .proj-btn { display: flex; align-items: center; gap: 6px; height: 30px; padding: 0 10px; border: 1px solid transparent; border-radius: var(--radius); background: none; cursor: pointer; }
  .proj-btn:hover { border-color: var(--line-strong); background: var(--surface); }
  .org { color: var(--text-2); }
  .sep { color: var(--text-3); }
  .menu { position: absolute; top: 36px; left: 0; min-width: 240px; padding: 4px; box-shadow: var(--shadow); display: flex; flex-direction: column; }
  .menu a { padding: 7px 10px; border-radius: 6px; }
  .menu a:hover, .menu a.active { background: var(--bg); }
  nav { display: flex; gap: 2px; }
  nav a { padding: 6px 10px; border-radius: 6px; color: var(--text-2); font-weight: 500; }
  nav a:hover { color: var(--text); background: rgba(0, 0, 0, 0.035); }
  nav a.active { color: var(--text); background: var(--surface); box-shadow: inset 0 0 0 1px var(--line); }
  .spacer { flex: 1; }
  .user { display: flex; align-items: center; gap: 12px; font-size: 13px; }
  main { max-width: 1320px; margin: 0 auto; padding: 20px 24px 64px; }
  .lnk { color: var(--accent); }
</style>
