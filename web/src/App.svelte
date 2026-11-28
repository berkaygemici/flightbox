<script lang="ts">
  import { onMount } from 'svelte';
  import { fade } from 'svelte/transition';
  import { setUnauthorizedHandler } from './lib/api';
  import Icon from './lib/Icon.svelte';
  import Logo from './lib/Logo.svelte';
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
  const initials = $derived((session.user?.name || session.user?.email || '?').slice(0, 1).toUpperCase());

  let menuOpen = $state(false);
</script>

{#if error}
  <div class="empty"><strong>Could not reach the server</strong>{error}</div>
{:else if router.route.name === 'login'}
  <Login />
{:else if !session.ready}
  <div class="boot"><div class="spin"></div></div>
{:else if session.user}
  <div class="shell">
    <aside class="rail">
      <a class="brand" href="/" use:link aria-label="flightbox home">
        <Logo size={24} />
        <span>flightbox</span>
      </a>

      {#if current}
        <div class="project">
          <button class="proj" onclick={() => (menuOpen = !menuOpen)} aria-haspopup="menu" aria-expanded={menuOpen}>
            <span class="proj-glyph">{current.name.slice(0, 1).toUpperCase()}</span>
            <span class="proj-text">
              <span class="proj-name">{current.name}</span>
              <span class="proj-org">{current.organization.slug}</span>
            </span>
            <Icon name="chevron-down" size={14} />
          </button>
          {#if menuOpen}
            <div class="menu proj-menu" role="menu" transition:fade={{ duration: 90 }}>
              <div class="hint">Projects</div>
              {#each session.projects as p (p.id)}
                <a href="/{p.organization.slug}/{p.slug}/issues" use:link onclick={() => (menuOpen = false)} class:active={p.id === current.id}>
                  <span>{p.name}</span>
                  {#if p.id === current.id}<Icon name="check" size={14} />{/if}
                </a>
              {/each}
            </div>
          {/if}
        </div>

        <nav>
          <a href="{base}/issues" use:link class:active={section === 'issues'}><Icon name="issues" /> Issues</a>
          <a href="{base}/releases" use:link class:active={section === 'releases'}><Icon name="releases" /> Releases</a>
          <a href="{base}/settings" use:link class:active={section === 'settings'}><Icon name="settings" /> Settings</a>
        </nav>
      {/if}

      <div class="grow"></div>

      <div class="me">
        <span class="avatar">{initials}</span>
        <span class="me-text" title={session.user.email}>{session.user.name || session.user.email}</span>
        <button class="btn ghost sm icon" title="Sign out" aria-label="Sign out" onclick={async () => { await session.logout(); router.go('/login'); }}>
          <Icon name="logout" size={15} />
        </button>
      </div>
    </aside>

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
        {#if !session.projects.length}<div class="empty"><strong>No projects yet</strong>Create one with <code>flightbox init</code>.</div>{/if}
      {:else}
        <div class="empty"><strong>Nothing here</strong><a href="/" use:link class="lnk">Back to issues</a></div>
      {/if}
    </main>
  </div>
{/if}

<svelte:window onclick={(e) => { if (menuOpen && !(e.target as HTMLElement).closest('.project')) menuOpen = false; }} />

<style>
  .boot { display: grid; place-items: center; height: 100vh; }
  .shell { display: grid; grid-template-columns: 232px minmax(0, 1fr); min-height: 100vh; }

  .rail {
    position: sticky; top: 0; height: 100vh; display: flex; flex-direction: column; gap: 4px;
    padding: 16px 12px 12px; background: var(--rail); border-right: 1px solid var(--line);
  }
  .brand { display: flex; align-items: center; gap: 10px; padding: 2px 8px 16px; font-weight: 650; font-size: 15.5px; letter-spacing: -0.02em; }

  .project { position: relative; margin-bottom: 14px; }
  .proj {
    all: unset; box-sizing: border-box; width: 100%; display: flex; align-items: center; gap: 10px; padding: 7px 8px;
    border-radius: var(--r); cursor: pointer; color: var(--ink-3); border: 1px solid var(--line); background: var(--canvas);
    box-shadow: 0 1px 0 rgba(18, 19, 22, 0.03); transition: border-color 120ms var(--ease);
  }
  .proj:hover { border-color: var(--line-2); }
  .proj-glyph { width: 28px; height: 28px; border-radius: 7px; background: var(--ink); color: #fff; display: grid; place-items: center; font-weight: 600; font-size: 13px; flex-shrink: 0; }
  .proj-text { display: flex; flex-direction: column; min-width: 0; flex: 1; line-height: 1.25; }
  .proj-name { color: var(--ink); font-weight: 600; font-size: 13.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .proj-org { color: var(--ink-3); font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .proj-menu { top: calc(100% + 6px); left: 0; right: 0; }

  nav { display: flex; flex-direction: column; gap: 1px; }
  nav a {
    position: relative; display: flex; align-items: center; gap: 10px; height: 34px; padding: 0 10px; border-radius: 7px;
    color: var(--ink-2); font-weight: 500; transition: background 120ms var(--ease), color 120ms var(--ease);
  }
  nav a :global(svg) { color: var(--ink-3); transition: color 120ms var(--ease); }
  nav a:hover { background: rgba(18, 19, 22, 0.045); color: var(--ink); }
  nav a.active { background: var(--canvas); color: var(--ink); box-shadow: 0 0 0 1px var(--line), 0 1px 2px rgba(18, 19, 22, 0.05); }
  nav a.active :global(svg) { color: var(--ink); }
  nav a.active::before { content: ''; position: absolute; left: -12px; top: 9px; bottom: 9px; width: 3px; border-radius: 0 3px 3px 0; background: var(--signal); }

  .grow { flex: 1; }
  .me { display: flex; align-items: center; gap: 9px; padding: 8px 4px 0 6px; border-top: 1px solid var(--line); }
  .avatar { width: 26px; height: 26px; border-radius: 50%; background: #e4e4de; color: var(--ink-2); display: grid; place-items: center; font-size: 12px; font-weight: 600; flex-shrink: 0; }
  .me-text { flex: 1; min-width: 0; font-size: 12.5px; color: var(--ink-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

  main { min-width: 0; padding: 28px 40px 80px; max-width: 1560px; width: 100%; margin: 0 auto; }

  @media (max-width: 900px) {
    .shell { grid-template-columns: 1fr; }
    .rail { position: static; height: auto; flex-direction: row; align-items: center; flex-wrap: wrap; padding: 10px 14px; border-right: 0; border-bottom: 1px solid var(--line); }
    .brand { padding: 0 6px 0 0; }
    .project { margin: 0; }
    nav { flex-direction: row; }
    nav a.active::before { display: none; }
    .grow, .me-text { display: none; }
    .me { border: 0; padding: 0; }
    main { padding: 20px 16px 56px; }
  }
</style>
