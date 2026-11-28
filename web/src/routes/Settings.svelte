<script lang="ts">
  import { api, type Project } from '../lib/api';
  import { ago, bytes } from '../lib/format';
  import { link } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';

  let { project, tab }: { project: Project; tab: string } = $props();
  const org = $derived(project.organization.slug);
  const pbase = $derived(`/projects/${org}/${project.slug}`);
  const base = $derived(`/${org}/${project.slug}/settings`);
  const TABS = [
    { key: 'keys', label: 'Client keys' },
    { key: 'alerts', label: 'Alerts' },
    { key: 'debug-files', label: 'Debug files' },
    { key: 'project', label: 'Data & privacy' },
    { key: 'members', label: 'Members' },
    { key: 'tokens', label: 'API tokens' },
  ];

  let data = $state<any>(null);
  let error = $state<string | null>(null);
  let notice = $state<string | null>(null);

  async function load() {
    data = null;
    error = null;
    try {
      if (tab === 'keys') data = await api.get(`${pbase}/keys/`);
      else if (tab === 'alerts') data = await api.get(`${pbase}/alert-rules/`);
      else if (tab === 'debug-files') data = await api.get(`${pbase}/files/dsyms/`);
      else if (tab === 'project') data = await api.get(`${pbase}/`);
      else if (tab === 'members') data = await api.get(`/organizations/${org}/members/`);
      else if (tab === 'tokens') data = await api.get('/api-tokens/');
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }
  $effect(() => {
    void [tab, pbase];
    load();
  });

  async function run(f: () => Promise<unknown>, ok?: string) {
    error = null;
    notice = null;
    try {
      await f();
      if (ok) notice = ok;
      await load();
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  // Alerts form
  let alertForm = $state({ name: 'Crashes and regressions', webhook: '', newIssue: true, regression: true, fatal: true, freq: false, freqCount: 100, freqWindow: 60, health: false, threshold: 99.5, envs: '' });
  function alertBody() {
    const conditions: unknown[] = [];
    if (alertForm.newIssue) conditions.push({ type: 'new_issue' });
    if (alertForm.regression) conditions.push({ type: 'regression' });
    if (alertForm.fatal) conditions.push({ type: 'fatal' });
    if (alertForm.freq) conditions.push({ type: 'frequency', count: Number(alertForm.freqCount), window_minutes: Number(alertForm.freqWindow) });
    if (alertForm.health) conditions.push({ type: 'crash_free_drop', threshold: Number(alertForm.threshold), window_minutes: 60, min_sessions: 20 });
    const envs = alertForm.envs.split(',').map((s) => s.trim()).filter(Boolean);
    return { name: alertForm.name, conditions, filters: envs.length ? { environment: envs } : {}, actions: [{ type: 'discord', webhook_url: alertForm.webhook }], frequency_minutes: 30 };
  }
  function describe(c: any): string {
    switch (c.type) {
      case 'new_issue': return 'new issue';
      case 'regression': return 'regression';
      case 'fatal': return 'crash';
      case 'frequency': return `${c.count}+ events in ${c.window_minutes} min`;
      case 'crash_free_drop': return `crash-free below ${c.threshold}%`;
      default: return c.type;
    }
  }

  // Members / tokens forms
  let member = $state({ email: '', password: '', isAdmin: false });
  let tokenName = $state('');
  let newToken = $state<string | null>(null);
  let orgToken = $state<string | null>(null);

  let retention = $state({ events: 90, dumps: 30 });
  $effect(() => {
    if (tab === 'project' && data) retention = { events: data.eventRetentionDays, dumps: data.minidumpRetentionDays };
  });
</script>

<div class="wrap">
  <nav class="side">
    {#each TABS as t}
      <a href="{base}/{t.key}" use:link class:active={tab === t.key}>{t.label}</a>
    {/each}
  </nav>
  <section class="body">
    {#if error}<div class="err" role="alert">{error}</div>{/if}
    {#if notice}<div class="ok">{notice}</div>{/if}
    {#if !data && !error}
      <div class="spin"></div>
    {:else if tab === 'keys' && data}
      <h2>Client keys (DSN)</h2>
      <p class="muted">Set the DSN in the Sentry options of the game. Nothing else changes in the client.</p>
      {#each data as k (k.id)}
        <div class="card box">
          <div class="row"><strong>{k.name}</strong>{#if !k.isActive}<span class="badge neutral">disabled</span>{/if}<span class="faint">created {ago(k.dateCreated)}</span></div>
          <label class="lbl">DSN<input class="input mono wide" readonly value={k.dsn.public} onfocus={(e) => (e.target as HTMLInputElement).select()} /></label>
          <label class="lbl">Minidump endpoint (crashpad)<input class="input mono wide" readonly value={k.dsn.minidump} onfocus={(e) => (e.target as HTMLInputElement).select()} /></label>
          {#if session.isAdmin}
            <form class="row" onsubmit={(e) => { e.preventDefault(); const f = new FormData(e.currentTarget as HTMLFormElement); const c = Number(f.get('count')); const w = Number(f.get('window')); run(() => api.put(`${pbase}/keys/${k.id}/`, { rateLimit: c > 0 ? { count: c, window: w } : null }), 'Rate limit saved'); }}>
              <span class="muted">Rate limit</span>
              <input class="input num" name="count" type="number" min="0" placeholder="events" value={k.rateLimit?.count ?? ''} /> per
              <select class="input" name="window" value={String(k.rateLimit?.window ?? 60)}><option value="60">minute</option><option value="3600">hour</option><option value="86400">day</option></select>
              <button class="btn small">Save</button>
              <button type="button" class="btn small" onclick={() => run(() => api.put(`${pbase}/keys/${k.id}/`, { isActive: !k.isActive }))}>{k.isActive ? 'Disable' : 'Enable'}</button>
            </form>
          {/if}
        </div>
      {/each}
      {#if session.isAdmin}<button class="btn" onclick={() => run(() => api.post(`${pbase}/keys/`, { name: 'New key' }), 'Key created')}>New key</button>{/if}
    {:else if tab === 'alerts' && data}
      <h2>Alerts</h2>
      <p class="muted">Rules post to a Discord channel webhook. A rule fires at most every 30 minutes per issue.</p>
      {#each data as r (r.id)}
        <div class="card box">
          <div class="row"><strong>{r.name}</strong><span class="faint">{r.conditions.map(describe).join(' · ')}</span></div>
          <div class="row faint">{r.filters?.environment ? `environments: ${r.filters.environment.join(', ')}` : 'all environments'} · last fired {r.lastFired ? ago(r.lastFired) : 'never'}</div>
          <div class="row">
            <button class="btn small" onclick={() => run(() => api.post(`${pbase}/alert-rules/${r.id}/test/`), 'Test message sent')}>Send test</button>
            <button class="btn small danger" onclick={() => run(() => api.del(`${pbase}/alert-rules/${r.id}/`))}>Delete</button>
          </div>
        </div>
      {/each}
      <form class="card box" onsubmit={(e) => { e.preventDefault(); run(() => api.post(`${pbase}/alert-rules/`, alertBody()), 'Rule created'); }}>
        <strong>New rule</strong>
        <label class="lbl">Name<input class="input wide" bind:value={alertForm.name} required /></label>
        <label class="lbl">Discord webhook URL<input class="input wide mono" bind:value={alertForm.webhook} placeholder="https://discord.com/api/webhooks/…" required /></label>
        <div class="checks">
          <label><input type="checkbox" bind:checked={alertForm.newIssue} /> New issue</label>
          <label><input type="checkbox" bind:checked={alertForm.regression} /> Regression</label>
          <label><input type="checkbox" bind:checked={alertForm.fatal} /> Crash</label>
          <label><input type="checkbox" bind:checked={alertForm.freq} /> More than <input class="input num" type="number" bind:value={alertForm.freqCount} /> events in <input class="input num" type="number" bind:value={alertForm.freqWindow} /> min</label>
          <label><input type="checkbox" bind:checked={alertForm.health} /> Crash-free sessions below <input class="input num" type="number" step="0.1" bind:value={alertForm.threshold} />%</label>
        </div>
        <label class="lbl">Only these environments (comma separated, empty = all)<input class="input wide" bind:value={alertForm.envs} placeholder="demo, production" /></label>
        <div><button class="btn primary">Create rule</button></div>
      </form>
    {:else if tab === 'debug-files' && data}
      <h2>Debug files</h2>
      <p class="muted">Uploaded with <code>sentry-cli debug-files upload --wait</code>. Unity's engine and Microsoft's system symbols come from their public symbol servers.</p>
      {#if !data.length}<div class="empty card">No debug files yet.</div>{/if}
      <div class="card list">
        {#each data as d (d.id)}
          <div class="dif">
            <span class="mono name">{d.objectName}</span>
            <span class="mono faint">{d.debugId}</span>
            <span class="faint">{d.symbolType}{d.cpuName && d.cpuName !== 'unknown' ? ` · ${d.cpuName}` : ''} · {d.data.features.join(', ')}</span>
            <span class="faint">{ago(d.dateCreated)}</span>
          </div>
        {/each}
      </div>
    {:else if tab === 'project' && data}
      <h2>Data & privacy</h2>
      <p class="muted">Player IPs, user names in paths, machine names and sensitive keys are scrubbed before anything is stored. Minidumps hold pieces of a player's memory and expire before the events.</p>
      <form class="card box" onsubmit={(e) => { e.preventDefault(); run(() => api.put(`${pbase}/`, { eventRetentionDays: Number(retention.events), minidumpRetentionDays: Number(retention.dumps) }), 'Saved'); }}>
        <label class="lbl">Keep events for (days)<input class="input num" type="number" min="1" max="3650" bind:value={retention.events} disabled={!session.isAdmin} /></label>
        <label class="lbl">Keep minidumps for (days)<input class="input num" type="number" min="1" max="3650" bind:value={retention.dumps} disabled={!session.isAdmin} /></label>
        {#if session.isAdmin}<div><button class="btn primary">Save</button></div>{/if}
      </form>
    {:else if tab === 'members' && data}
      <h2>Members</h2>
      <div class="card list">
        {#each data as m (m.id)}
          <div class="dif">
            <span>{m.name} <span class="faint">{m.email}</span></span>
            <span>{m.isAdmin ? 'Admin' : 'Member'}</span>
            <span class="faint">joined {ago(m.dateJoined)}</span>
            {#if session.isAdmin && m.id !== session.user?.id}
              <button class="btn small danger" onclick={() => run(() => api.del(`/organizations/${org}/members/${m.id}/`))}>Remove</button>
            {/if}
          </div>
        {/each}
      </div>
      {#if session.isAdmin}
        <form class="card box" onsubmit={(e) => { e.preventDefault(); run(() => api.post(`/organizations/${org}/members/`, member), 'Member added'); }}>
          <strong>Add member</strong>
          <div class="row">
            <input class="input" type="email" placeholder="email" bind:value={member.email} required />
            <input class="input" type="password" placeholder="password (10+ characters)" bind:value={member.password} minlength="10" required />
            <label><input type="checkbox" bind:checked={member.isAdmin} /> admin</label>
            <button class="btn primary">Add</button>
          </div>
        </form>
      {/if}
    {:else if tab === 'tokens' && data}
      <h2>API tokens</h2>
      {#if newToken}<div class="ok">New token (shown once): <code class="tok">{newToken}</code></div>{/if}
      <div class="card list">
        {#each data as t (t.id)}
          <div class="dif">
            <span>{t.name}</span><span class="mono faint">{t.tokenLastCharacters}</span>
            <span class="faint">used {t.lastUsed ? ago(t.lastUsed) : 'never'}</span>
            <button class="btn small danger" onclick={() => run(() => api.del(`/api-tokens/${t.id}/`))}>Revoke</button>
          </div>
        {/each}
      </div>
      <form class="row" onsubmit={async (e) => { e.preventDefault(); const r: any = await api.post('/api-tokens/', { name: tokenName || 'token' }); newToken = r.token; tokenName = ''; load(); }}>
        <input class="input" placeholder="token name" bind:value={tokenName} /><button class="btn">Create personal token</button>
      </form>
      {#if session.isAdmin}
        <div class="card box">
          <strong>Build machine token</strong>
          <p class="muted">An organization token for <code>sentry-cli</code> in the game's build. It carries this server's URL, so setting <code>SENTRY_AUTH_TOKEN</code> is the only change.</p>
          {#if orgToken}<code class="tok">{orgToken}</code>{/if}
          <div><button class="btn" onclick={async () => { const r: any = await api.post(`/organizations/${org}/org-auth-tokens/`, { name: 'build' }); orgToken = r.token; }}>Create organization token</button></div>
        </div>
      {/if}
    {/if}
  </section>
</div>

<style>
  .wrap { display: grid; grid-template-columns: 190px 1fr; gap: 28px; }
  .side { display: flex; flex-direction: column; gap: 2px; position: sticky; top: 72px; align-self: start; }
  .side a { padding: 6px 10px; border-radius: 6px; color: var(--text-2); }
  .side a:hover { background: rgba(0, 0, 0, 0.035); color: var(--text); }
  .side a.active { background: var(--surface); color: var(--text); box-shadow: inset 0 0 0 1px var(--line); font-weight: 500; }
  .body { display: flex; flex-direction: column; gap: 14px; max-width: 860px; }
  h2 { font-size: 18px; }
  .muted { margin: -6px 0 0; }
  .box { padding: 14px 16px; display: flex; flex-direction: column; gap: 10px; }
  .row { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
  .lbl { display: flex; flex-direction: column; gap: 4px; font-size: 12.5px; color: var(--text-2); }
  .wide { width: 100%; }
  .num { width: 84px; }
  .checks { display: flex; flex-direction: column; gap: 8px; font-size: 13px; }
  .checks label { display: flex; gap: 8px; align-items: center; }
  .list { overflow: hidden; }
  .dif { display: grid; grid-template-columns: minmax(0, 1.2fr) minmax(0, 1.4fr) minmax(0, 1fr) auto; gap: 12px; align-items: center; padding: 8px 14px; border-bottom: 1px solid var(--line); font-size: 13px; }
  .dif:last-child { border-bottom: 0; }
  .dif span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .name { font-weight: 600; }
  .err { background: var(--fatal-soft); color: var(--fatal); padding: 8px 12px; border-radius: 8px; }
  .ok { background: var(--new-soft); color: #13603b; padding: 8px 12px; border-radius: 8px; word-break: break-all; }
  .tok { word-break: break-all; background: var(--bg); padding: 4px 6px; border-radius: 4px; }
</style>
