<script lang="ts">
  import { api, type Project } from '../lib/api';
  import { ago, bytes } from '../lib/format';
  import Icon from '../lib/Icon.svelte';
  import { link } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';

  let { project, tab }: { project: Project; tab: string } = $props();
  const org = $derived(project.organization.slug);
  const pbase = $derived(`/projects/${org}/${project.slug}`);
  const base = $derived(`/${org}/${project.slug}/settings`);
  const TABS = [
    { key: 'keys', label: 'Client keys', icon: 'key' },
    { key: 'alerts', label: 'Alerts', icon: 'bell' },
    { key: 'debug-files', label: 'Debug files', icon: 'file' },
    { key: 'project', label: 'Data & privacy', icon: 'shield' },
    { key: 'members', label: 'Members', icon: 'users' },
    { key: 'tokens', label: 'API tokens', icon: 'token' },
  ] as const;

  let copied = $state<string | null>(null);
  async function copy(text: string) {
    await navigator.clipboard.writeText(text);
    copied = text;
    setTimeout(() => (copied = null), 1400);
  }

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

<header class="head">
  <h1>Settings</h1>
  <p class="faint">{project.name}</p>
</header>

<div class="wrap">
  <nav class="side">
    {#each TABS as t}
      <a href="{base}/{t.key}" use:link class:on={tab === t.key}><Icon name={t.icon} size={15} /> {t.label}</a>
    {/each}
  </nav>
  <section class="body">
    {#if error}<div class="msg err" role="alert">{error}</div>{/if}
    {#if notice}<div class="msg ok"><Icon name="check" size={14} stroke={2} /> {notice}</div>{/if}
    {#if !data && !error}
      <div class="spin"></div>
    {:else if tab === 'keys' && data}
      <div class="intro">
        <h2>Client keys</h2>
        <p>Put the DSN into the game's Sentry options. Nothing else in the client changes.</p>
      </div>
      {#each data as k (k.id)}
        <div class="panel box">
          <div class="box-h">
            <strong>{k.name}</strong>
            {#if k.isActive}<span class="pill good">active</span>{:else}<span class="pill plain">disabled</span>{/if}
            <span class="faint grow">created {ago(k.dateCreated)}</span>
          </div>
          {#each [['DSN', k.dsn.public], ['Minidump endpoint (crashpad)', k.dsn.minidump]] as [label, value]}
            <div class="field">
              <span class="lbl">{label}</span>
              <div class="copyrow">
                <input class="input mono" readonly {value} onfocus={(e) => (e.target as HTMLInputElement).select()} />
                <button type="button" class="btn" onclick={() => copy(value)}>{copied === value ? 'Copied' : 'Copy'}</button>
              </div>
            </div>
          {/each}
          {#if session.isAdmin}
            <form class="line" onsubmit={(e) => { e.preventDefault(); const f = new FormData(e.currentTarget as HTMLFormElement); const c = Number(f.get('count')); const w = Number(f.get('window')); run(() => api.put(`${pbase}/keys/${k.id}/`, { rateLimit: c > 0 ? { count: c, window: w } : null }), 'Rate limit saved'); }}>
              <span class="lbl">Rate limit</span>
              <input class="input num" name="count" type="number" min="0" placeholder="none" value={k.rateLimit?.count ?? ''} />
              <span class="faint">events per</span>
              <select class="input" name="window" value={String(k.rateLimit?.window ?? 60)}><option value="60">minute</option><option value="3600">hour</option><option value="86400">day</option></select>
              <button class="btn sm">Save</button>
              <span class="grow"></span>
              <button type="button" class="btn sm {k.isActive ? 'danger' : ''}" onclick={() => run(() => api.put(`${pbase}/keys/${k.id}/`, { isActive: !k.isActive }))}>{k.isActive ? 'Disable key' : 'Enable key'}</button>
            </form>
          {/if}
        </div>
      {/each}
      {#if session.isAdmin}<div><button class="btn" onclick={() => run(() => api.post(`${pbase}/keys/`, { name: 'New key' }), 'Key created')}>New key</button></div>{/if}
    {:else if tab === 'alerts' && data}
      <div class="intro">
        <h2>Alerts</h2>
        <p>Rules post to a Discord channel webhook. A rule fires at most every 30 minutes per issue.</p>
      </div>
      {#if data.length}
        <div class="panel list">
          {#each data as r (r.id)}
            <div class="item">
              <span class="item-ic"><Icon name="bell" size={15} /></span>
              <div class="item-t">
                <strong>{r.name}</strong>
                <div class="chips">{#each r.conditions as c}<span class="pill plain">{describe(c)}</span>{/each}</div>
                <div class="faint small">{r.filters?.environment ? `Only ${r.filters.environment.join(', ')}` : 'All environments'} · last fired {r.lastFired ? ago(r.lastFired) : 'never'}</div>
              </div>
              <button class="btn sm" onclick={() => run(() => api.post(`${pbase}/alert-rules/${r.id}/test/`), 'Test message sent')}>Send test</button>
              <button class="btn sm danger" onclick={() => run(() => api.del(`${pbase}/alert-rules/${r.id}/`))}>Delete</button>
            </div>
          {/each}
        </div>
      {/if}
      <form class="panel box" onsubmit={(e) => { e.preventDefault(); run(() => api.post(`${pbase}/alert-rules/`, alertBody()), 'Rule created'); }}>
        <div class="box-h"><strong>New rule</strong></div>
        <label class="field"><span class="lbl">Name</span><input class="input" bind:value={alertForm.name} required /></label>
        <label class="field"><span class="lbl">Discord webhook URL</span><input class="input mono" bind:value={alertForm.webhook} placeholder="https://discord.com/api/webhooks/…" required /></label>
        <div class="field">
          <span class="lbl">Fire when</span>
          <div class="checks">
            <label><input type="checkbox" bind:checked={alertForm.newIssue} /> A new issue appears</label>
            <label><input type="checkbox" bind:checked={alertForm.regression} /> A resolved issue comes back</label>
            <label><input type="checkbox" bind:checked={alertForm.fatal} /> The game crashes</label>
            <label><input type="checkbox" bind:checked={alertForm.freq} /> More than <input class="input num" type="number" bind:value={alertForm.freqCount} /> events in <input class="input num" type="number" bind:value={alertForm.freqWindow} /> minutes</label>
            <label><input type="checkbox" bind:checked={alertForm.health} /> Crash-free sessions drop below <input class="input num" type="number" step="0.1" bind:value={alertForm.threshold} /> %</label>
          </div>
        </div>
        <label class="field"><span class="lbl">Only these environments <span class="faint">(comma separated, empty means all)</span></span><input class="input" bind:value={alertForm.envs} placeholder="demo, production" /></label>
        <div><button class="btn primary">Create rule</button></div>
      </form>
    {:else if tab === 'debug-files' && data}
      <div class="intro">
        <h2>Debug files</h2>
        <p>Uploaded with <code>sentry-cli debug-files upload --wait</code>. Unity's engine and Microsoft's system symbols come from their public symbol servers.</p>
      </div>
      {#if !data.length}
        <div class="empty panel"><strong>No debug files yet</strong>They appear after the first build upload.</div>
      {:else}
        <div class="panel list">
          {#each data as d (d.id)}
            <div class="item">
              <span class="item-ic"><Icon name="file" size={15} /></span>
              <div class="item-t">
                <strong class="mono">{d.objectName}</strong>
                <div class="faint small mono">{d.debugId}</div>
              </div>
              <span class="pill plain">{d.symbolType}{d.cpuName && d.cpuName !== 'unknown' ? ` · ${d.cpuName}` : ''}</span>
              <span class="faint small feat">{d.data.features.join(', ')}</span>
              <span class="faint small">{ago(d.dateCreated)}</span>
            </div>
          {/each}
        </div>
      {/if}
    {:else if tab === 'project' && data}
      <div class="intro">
        <h2>Data & privacy</h2>
        <p>Player IPs, user names in paths, machine names and sensitive keys are scrubbed before anything is stored. Minidumps hold pieces of a player's memory and expire before the events.</p>
      </div>
      <form class="panel box" onsubmit={(e) => { e.preventDefault(); run(() => api.put(`${pbase}/`, { eventRetentionDays: Number(retention.events), minidumpRetentionDays: Number(retention.dumps) }), 'Saved'); }}>
        <div class="box-h"><strong>Retention</strong></div>
        <div class="grid2">
          <label class="field"><span class="lbl">Keep events for</span><span class="suffix"><input class="input num" type="number" min="1" max="3650" bind:value={retention.events} disabled={!session.isAdmin} /> days</span></label>
          <label class="field"><span class="lbl">Keep minidumps for</span><span class="suffix"><input class="input num" type="number" min="1" max="3650" bind:value={retention.dumps} disabled={!session.isAdmin} /> days</span></label>
        </div>
        {#if session.isAdmin}<div><button class="btn primary">Save</button></div>{/if}
      </form>
    {:else if tab === 'members' && data}
      <div class="intro"><h2>Members</h2><p>Everyone who can sign in to this organization.</p></div>
      <div class="panel list">
        {#each data as m (m.id)}
          <div class="item">
            <span class="avatar">{(m.name || m.email).slice(0, 1).toUpperCase()}</span>
            <div class="item-t"><strong>{m.name || m.email}</strong><div class="faint small">{m.email}</div></div>
            <span class="pill {m.isAdmin ? 'new' : 'plain'}">{m.isAdmin ? 'Admin' : 'Member'}</span>
            <span class="faint small">joined {ago(m.dateJoined)}</span>
            {#if session.isAdmin && m.id !== session.user?.id}
              <button class="btn sm danger" onclick={() => run(() => api.del(`/organizations/${org}/members/${m.id}/`))}>Remove</button>
            {/if}
          </div>
        {/each}
      </div>
      {#if session.isAdmin}
        <form class="panel box" onsubmit={(e) => { e.preventDefault(); run(() => api.post(`/organizations/${org}/members/`, member), 'Member added'); }}>
          <div class="box-h"><strong>Add member</strong></div>
          <div class="line">
            <input class="input grow" type="email" placeholder="Email" bind:value={member.email} required />
            <input class="input grow" type="password" placeholder="Password (10+ characters)" bind:value={member.password} minlength="10" required />
            <label class="inline"><input type="checkbox" bind:checked={member.isAdmin} /> Admin</label>
            <button class="btn primary">Add</button>
          </div>
        </form>
      {/if}
    {:else if tab === 'tokens' && data}
      <div class="intro"><h2>API tokens</h2><p>Personal tokens act as you; organization tokens are for build machines.</p></div>
      {#if newToken}<div class="msg ok tokmsg">New token, shown once: <code class="tok">{newToken}</code><button class="btn sm" onclick={() => copy(newToken ?? '')}>{copied === newToken ? 'Copied' : 'Copy'}</button></div>{/if}
      {#if data.length}
        <div class="panel list">
          {#each data as t (t.id)}
            <div class="item">
              <span class="item-ic"><Icon name="token" size={15} /></span>
              <div class="item-t"><strong>{t.name}</strong><div class="faint small mono">…{t.tokenLastCharacters}</div></div>
              <span class="faint small">used {t.lastUsed ? ago(t.lastUsed) : 'never'}</span>
              <button class="btn sm danger" onclick={() => run(() => api.del(`/api-tokens/${t.id}/`))}>Revoke</button>
            </div>
          {/each}
        </div>
      {/if}
      <form class="line" onsubmit={async (e) => { e.preventDefault(); const r: any = await api.post('/api-tokens/', { name: tokenName || 'token' }); newToken = r.token; tokenName = ''; load(); }}>
        <input class="input grow" placeholder="Token name" bind:value={tokenName} /><button class="btn">Create personal token</button>
      </form>
      {#if session.isAdmin}
        <div class="panel box">
          <div class="box-h"><strong>Build machine token</strong></div>
          <p class="muted">An organization token for <code>sentry-cli</code> in the game's build. It carries this server's URL, so setting <code>SENTRY_AUTH_TOKEN</code> is the only change.</p>
          {#if orgToken}<div class="copyrow"><input class="input mono" readonly value={orgToken} /><button class="btn" onclick={() => copy(orgToken ?? '')}>{copied === orgToken ? 'Copied' : 'Copy'}</button></div>{/if}
          <div><button class="btn" onclick={async () => { const r: any = await api.post(`/organizations/${org}/org-auth-tokens/`, { name: 'build' }); orgToken = r.token; }}>Create organization token</button></div>
        </div>
      {/if}
    {/if}
  </section>
</div>

<style>
  .head { margin-bottom: 24px; }
  h1 { font-size: 26px; letter-spacing: -0.025em; margin-bottom: 4px; }
  .wrap { display: grid; grid-template-columns: 200px minmax(0, 1fr); gap: 40px; }
  .side { display: flex; flex-direction: column; gap: 1px; position: sticky; top: 24px; align-self: start; }
  .side a { display: flex; align-items: center; gap: 10px; height: 34px; padding: 0 10px; border-radius: 7px; color: var(--ink-2); font-weight: 500; }
  .side a :global(svg) { color: var(--ink-3); }
  .side a:hover { background: var(--hover); color: var(--ink); }
  .side a.on { background: var(--sunk); color: var(--ink); box-shadow: inset 0 0 0 1px var(--line); }
  .side a.on :global(svg) { color: var(--ink); }
  .body { display: flex; flex-direction: column; gap: 16px; max-width: 820px; min-width: 0; }
  .intro h2 { font-size: 18px; margin-bottom: 4px; }
  .intro p { color: var(--ink-2); max-width: 640px; }
  .box { padding: 18px 20px; display: flex; flex-direction: column; gap: 14px; }
  .box-h { display: flex; align-items: center; gap: 10px; }
  .box-h strong { font-size: 14.5px; }
  .grow { flex: 1; }
  .field { display: flex; flex-direction: column; gap: 6px; }
  .lbl { font-size: 12.5px; font-weight: 500; color: var(--ink-2); }
  .copyrow { display: flex; gap: 8px; }
  .copyrow .input { flex: 1; font-size: 12.5px; }
  .line { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; padding-top: 14px; border-top: 1px solid var(--line); }
  form.line:not(.box .line) { border-top: 0; padding-top: 0; }
  .num { width: 88px; }
  .checks { display: flex; flex-direction: column; gap: 10px; font-size: 13.5px; }
  .checks label, .inline { display: flex; gap: 9px; align-items: center; flex-wrap: wrap; }
  .checks .num { height: 30px; width: 76px; }
  .grid2 { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; }
  .suffix { display: flex; gap: 8px; align-items: center; color: var(--ink-2); }
  .list { overflow: hidden; }
  .item { display: flex; gap: 14px; align-items: center; padding: 12px 16px; border-bottom: 1px solid var(--line); font-size: 13px; }
  .item:last-child { border-bottom: 0; }
  .item-ic { width: 32px; height: 32px; border-radius: 8px; display: grid; place-items: center; background: var(--sunk); box-shadow: inset 0 0 0 1px var(--line); color: var(--ink-2); flex-shrink: 0; }
  .item-t { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 3px; }
  .item-t strong { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .chips { display: flex; gap: 5px; flex-wrap: wrap; }
  .small { font-size: 12px; }
  .feat { max-width: 160px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .avatar { width: 32px; height: 32px; border-radius: 50%; background: var(--sunk); box-shadow: inset 0 0 0 1px var(--line-2); display: grid; place-items: center; font-weight: 600; color: var(--ink-2); flex-shrink: 0; }
  .msg { display: flex; align-items: center; gap: 8px; padding: 10px 14px; border-radius: var(--r); font-size: 13px; }
  .msg.err { background: var(--crash-bg); color: var(--crash); }
  .msg.ok { background: var(--good-bg); color: var(--good); }
  .tokmsg { flex-wrap: wrap; }
  .tok { word-break: break-all; background: var(--canvas); padding: 3px 7px; border-radius: 5px; color: var(--ink); flex: 1; }
  code { background: var(--sunk); padding: 1px 5px; border-radius: 4px; box-shadow: inset 0 0 0 1px var(--line); }
  @media (max-width: 900px) {
    .wrap { grid-template-columns: 1fr; gap: 16px; }
    .side { position: static; flex-direction: row; flex-wrap: wrap; }
  }
</style>
