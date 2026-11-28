<script lang="ts">
  import { slide } from 'svelte/transition';
  import type { Frame } from './api';
  import { basename, shortFunction } from './format';

  // Frames arrive caller first (Sentry's order); they are shown most recent call first.
  let { frames, platform = '', expandAll = false }: { frames: Frame[]; platform?: string; expandAll?: boolean } = $props();

  const ordered = $derived([...frames].reverse());
  const hasInApp = $derived(ordered.some((f) => f.in_app));

  type Block = { kind: 'frame'; frame: Frame; index: number } | { kind: 'collapsed'; frames: { frame: Frame; index: number }[]; id: number };

  // Runs of non-in-app frames collapse into one row (the crashing frame always shows).
  const blocks = $derived.by<Block[]>(() => {
    if (!hasInApp || expandAll) return ordered.map((frame, index) => ({ kind: 'frame', frame, index }));
    const out: Block[] = [];
    let run: { frame: Frame; index: number }[] = [];
    const flush = () => {
      if (run.length === 1) out.push({ kind: 'frame', ...run[0] });
      else if (run.length > 1) out.push({ kind: 'collapsed', frames: run, id: run[0].index });
      run = [];
    };
    ordered.forEach((frame, index) => {
      if (frame.in_app || index === 0) {
        flush();
        out.push({ kind: 'frame', frame, index });
      } else run.push({ frame, index });
    });
    flush();
    return out;
  });

  let openRuns = $state<Set<number>>(new Set());
  let openFrames = $state<Set<number>>(new Set());
  // The innermost in-app frame with source starts open, as in Sentry.
  const firstInApp = $derived(ordered.findIndex((f) => f.in_app && (f.context_line || f.lineno)));
  $effect(() => {
    if (firstInApp >= 0 && ordered[firstInApp].context_line) openFrames = new Set([firstInApp]);
  });

  function toggleSet(s: Set<number>, k: number): Set<number> {
    const n = new Set(s);
    if (n.has(k)) n.delete(k);
    else n.add(k);
    return n;
  }

  function location(f: Frame): string {
    if (f.filename) return f.lineno ? `${f.filename}:${f.lineno}` : f.filename;
    return '';
  }
  function origin(f: Frame): string {
    if (f.module && !f.package?.includes('/') && !f.package?.includes('\\')) return f.module;
    return basename(f.package) || f.module || '';
  }
  const unsymbolicated = (f: Frame) => !f.function && !f.filename;
</script>

<ol class="frames">
  {#each blocks as b (b.kind === 'frame' ? `f${b.index}` : `c${b.id}`)}
    {#if b.kind === 'collapsed'}
      {#if openRuns.has(b.id)}
        {#each b.frames as { frame, index } (index)}
          {@render row(frame, index)}
        {/each}
        <li class="collapse"><button onclick={() => (openRuns = toggleSet(openRuns, b.id))}>Hide {b.frames.length} system frames</button></li>
      {:else}
        <li class="collapse"><button onclick={() => (openRuns = toggleSet(openRuns, b.id))}>{b.frames.length} system frames <span class="faint">({[...new Set(b.frames.map((x) => origin(x.frame)).filter(Boolean))].slice(0, 3).join(', ')})</span></button></li>
      {/if}
    {:else}
      {@render row(b.frame, b.index)}
    {/if}
  {/each}
</ol>

{#snippet row(f: Frame, index: number)}
  {@const open = openFrames.has(index)}
  {@const hasDetail = !!(f.context_line || f.instruction_addr || f.package || f.abs_path)}
  <li class="frame" class:inapp={f.in_app} class:crashing={index === 0} class:raw={unsymbolicated(f)}>
    <button class="line" onclick={() => hasDetail && (openFrames = toggleSet(openFrames, index))} aria-expanded={open} disabled={!hasDetail}>
      <span class="fn mono" title={f.function ?? f.raw_function ?? ''}>
        {#if unsymbolicated(f)}<span class="faint">{f.instruction_addr ?? '<unknown>'}</span>{:else}{shortFunction(f.function)}{/if}
      </span>
      <span class="pkg" title={f.package ?? f.module}>{origin(f)}</span>
      <span class="loc mono">{location(f)}</span>
      <span>{#if f.in_app}<span class="tag">app</span>{/if}</span>
    </button>
    {#if open}
      <div class="detail" transition:slide={{ duration: 160 }}>
        {#if f.context_line}
          <pre class="src mono">{#each f.pre_context ?? [] as l, i}<span class="ln">{(f.lineno ?? 0) - (f.pre_context?.length ?? 0) + i}</span>{l}
{/each}<span class="cur"><span class="ln">{f.lineno}</span>{f.context_line}</span>
{#each f.post_context ?? [] as l, i}<span class="ln">{(f.lineno ?? 0) + i + 1}</span>{l}
{/each}</pre>
        {/if}
        <dl class="facts">
          {#if f.abs_path}<dt>Path</dt><dd class="mono">{f.abs_path}</dd>{/if}
          {#if f.package}<dt>Package</dt><dd class="mono">{f.package}</dd>{/if}
          {#if f.function && f.function !== shortFunction(f.function)}<dt>Symbol</dt><dd class="mono">{f.function}</dd>{/if}
          {#if f.instruction_addr}<dt>Address</dt><dd class="mono">{f.instruction_addr}</dd>{/if}
          {#if f.trust}<dt>Found by</dt><dd>{f.trust}</dd>{/if}
          {#if f.data?.symbolicator_status && f.data.symbolicator_status !== 'symbolicated'}<dt>Symbols</dt><dd>{f.data.symbolicator_status.replace(/_/g, ' ')}</dd>{/if}
        </dl>
      </div>
    {/if}
  </li>
{/snippet}

<style>
  .frames { list-style: none; margin: 0; padding: 0; border: 1px solid var(--line); border-radius: 8px; overflow: hidden; background: var(--surface); }
  .frame { border-bottom: 1px solid var(--line); }
  .frame:last-child, .collapse:last-child { border-bottom: 0; }
  .line { all: unset; box-sizing: border-box; display: grid; grid-template-columns: minmax(0, 1fr) 190px 170px 40px; gap: 12px; align-items: center; width: 100%; padding: 7px 12px; cursor: pointer; min-height: 34px; }
  .line:disabled { cursor: default; }
  .line:hover:not(:disabled) { background: var(--surface-2); }
  .fn { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--text-2); }
  .inapp .fn { color: var(--text); font-weight: 600; }
  .crashing { box-shadow: inset 3px 0 0 var(--fatal); }
  .pkg { color: var(--text-3); font-size: 12px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .loc { color: var(--text-2); font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; text-align: right; }
  .inapp .loc { color: var(--accent); }
  .tag { font-size: 10.5px; font-weight: 700; letter-spacing: 0.04em; text-transform: uppercase; color: var(--accent); background: var(--accent-soft); padding: 1px 6px; border-radius: 4px; }
  .raw .fn { font-style: italic; }
  .collapse { border-bottom: 1px solid var(--line); background: var(--surface-2); }
  .collapse button { all: unset; display: block; width: 100%; box-sizing: border-box; padding: 6px 12px; font-size: 12.5px; color: var(--text-2); cursor: pointer; }
  .collapse button:hover { color: var(--text); }
  .detail { padding: 0 12px 10px; }
  .src { margin: 0 0 8px; padding: 8px 0; background: #fbfaf6; border: 1px solid var(--line); border-radius: 6px; overflow-x: auto; white-space: pre; line-height: 1.55; }
  .src .ln { display: inline-block; width: 44px; padding-right: 12px; text-align: right; color: var(--text-3); user-select: none; }
  .src .cur { display: block; background: #fff1c9; }
  .facts { display: grid; grid-template-columns: 90px 1fr; gap: 4px 12px; margin: 0; font-size: 12.5px; }
  .facts dt { color: var(--text-3); }
  .facts dd { margin: 0; word-break: break-all; }
</style>
