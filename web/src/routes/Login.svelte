<script lang="ts">
  import { router } from '../lib/router.svelte';
  import { session } from '../lib/session.svelte';

  let email = $state('');
  let password = $state('');
  let error = $state<string | null>(null);
  let busy = $state(false);

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = null;
    try {
      await session.login(email, password);
      const next = router.query.get('next');
      router.go(next && next.startsWith('/') && !next.startsWith('//') ? next : '/', { replace: true });
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }
</script>

<div class="wrap">
  <form class="card box" onsubmit={submit}>
    <div class="brand">
      <svg width="28" height="28" viewBox="0 0 16 16" aria-hidden="true"><rect x="1" y="1" width="14" height="14" rx="3.5" fill="#202733" /><path d="M4.2 9.6l2.2-3.1 2.1 2 2.4-3.2" stroke="#ff6a3d" stroke-width="1.6" fill="none" stroke-linecap="round" stroke-linejoin="round" /></svg>
      <h1>flightbox</h1>
    </div>
    <label>Email <input class="input" type="email" autocomplete="username" bind:value={email} required /></label>
    <label>Password <input class="input" type="password" autocomplete="current-password" bind:value={password} required /></label>
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <button class="btn primary" type="submit" disabled={busy}>{busy ? 'Signing in…' : 'Sign in'}</button>
  </form>
</div>

<style>
  .wrap { min-height: 100vh; display: grid; place-items: center; padding: 24px; }
  .box { width: 340px; padding: 28px; display: flex; flex-direction: column; gap: 14px; box-shadow: var(--shadow); }
  .brand { display: flex; align-items: center; gap: 10px; margin-bottom: 6px; }
  h1 { font-size: 20px; }
  label { display: flex; flex-direction: column; gap: 6px; font-size: 13px; color: var(--text-2); font-weight: 500; }
  .err { margin: 0; color: var(--fatal); font-size: 13px; }
  button { height: 36px; justify-content: center; }
</style>
