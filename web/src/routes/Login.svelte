<script lang="ts">
  import Logo from '../lib/Logo.svelte';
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
  <div class="trace" aria-hidden="true">
    <svg viewBox="0 0 1200 200" preserveAspectRatio="none">
      <path d="M0 120 H170 l22-60 38 104 26-70 16 26 H1200" />
    </svg>
  </div>
  <form class="box" onsubmit={submit}>
    <div class="brand">
      <Logo size={36} />
      <div>
        <h1>flightbox</h1>
        <p class="faint">Crash reports for your game</p>
      </div>
    </div>
    <label>
      <span>Email</span>
      <input class="input" type="email" autocomplete="username" bind:value={email} required />
    </label>
    <label>
      <span>Password</span>
      <input class="input" type="password" autocomplete="current-password" bind:value={password} required />
    </label>
    {#if error}<p class="err" role="alert">{error}</p>{/if}
    <button class="btn primary" type="submit" disabled={busy}>{busy ? 'Signing in…' : 'Sign in'}</button>
  </form>
</div>

<style>
  .wrap { position: relative; min-height: 100vh; display: grid; place-items: center; padding: 24px; background: var(--rail); overflow: hidden; }
  .trace { position: absolute; left: 0; right: 0; top: 50%; height: 200px; transform: translateY(-50%); pointer-events: none; }
  .trace svg { width: 100%; height: 100%; }
  .trace path { fill: none; stroke: var(--signal); stroke-width: 1.5; vector-effect: non-scaling-stroke; opacity: 0.35; stroke-dasharray: 2400; stroke-dashoffset: 2400; animation: draw 2.4s var(--ease) 200ms forwards; }
  @keyframes draw { to { stroke-dashoffset: 0; } }
  .box { position: relative; width: 360px; padding: 30px 30px 28px; display: flex; flex-direction: column; gap: 16px; background: var(--canvas); border: 1px solid var(--line); border-radius: 14px; box-shadow: var(--pop); }
  .brand { display: flex; align-items: center; gap: 14px; margin-bottom: 8px; }
  h1 { font-size: 20px; letter-spacing: -0.025em; }
  .brand p { font-size: 13px; margin-top: 1px; }
  label { display: flex; flex-direction: column; gap: 6px; font-size: 13px; color: var(--ink-2); font-weight: 500; }
  .input { height: 38px; }
  .err { color: var(--crash); font-size: 13px; background: var(--crash-bg); padding: 8px 10px; border-radius: 7px; }
  button { height: 40px; margin-top: 4px; font-size: 14px; }
</style>
