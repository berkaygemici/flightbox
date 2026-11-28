<script lang="ts">
  import { slide } from 'svelte/transition';
  import type { Frame } from './api';
  import { basename, shortFunction } from './format';
  import Icon from './Icon.svelte';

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

  function file(f: Frame): string {
    return f.filename ? basename(f.filename) : '';
  }
  function origin(f: Frame): string {
    if (f.module && !f.package?.includes('/') && !f.package?.includes('\\')) return f.module;
    return basename(f.package) || f.module || '';
  }
  const unsymbolicated = (f: Frame) => !f.function && !f.filename;
  const runOrigins = (fs: { frame: Frame }[]) => [...new Set(fs.map((x) => basename(x.frame.package) || x.frame.module || '').filter(Boolean))];
</script>

<ol class="st" class:flat={!hasInApp}>
  {#each blocks as b (b.kind === 'frame' ? `f${b.index}` : `c${b.id}`)}
    {#if b.kind === 'collapsed'}
      {@const origins = runOrigins(b.frames)}
      <li class="run" class:open={openRuns.has(b.id)}>
        <button onclick={() => (openRuns = toggleSet(openRuns, b.id))} aria-expanded={openRuns.has(b.id)}>
          <span class="chev"><Icon name="chevron-right" size={12} /></span>
          <span>{openRuns.has(b.id) ? 'Hide' : 'Show'} {b.frames.length} system frames</span>
          {#if origins.length}<span class="faint mono origins">{origins.slice(0, 3).join(' · ')}{origins.length > 3 ? ` +${origins.length - 3}` : ''}</span>{/if}
        </button>
        {#if openRuns.has(b.id)}
          <ol class="inner" transition:slide={{ duration: 180 }}>
            {#each b.frames as { frame, index } (index)}
              {@render row(frame, index)}
            {/each}
          </ol>
        {/if}
      </li>
    {:else}
      {@render row(b.frame, b.index)}
    {/if}
  {/each}
</ol>

{#snippet row(f: Frame, index: number)}
  {@const open = openFrames.has(index)}
  {@const hasDetail = !!(f.context_line || f.instruction_addr || f.package || f.abs_path)}
  <li class="fr" class:app={f.in_app} class:top={index === 0} class:raw={unsymbolicated(f)} class:open>
    <button class="line" onclick={() => hasDetail && (openFrames = toggleSet(openFrames, index))} aria-expanded={open} disabled={!hasDetail}>
      <span class="mark"></span>
      <span class="fn" title={f.function ?? f.raw_function ?? ''}>
        {#if unsymbolicated(f)}{f.instruction_addr ?? '<unknown>'}{:else}{shortFunction(f.function)}{/if}
      </span>
      <span class="loc">
        {#if file(f)}<span class="file" title={f.abs_path ?? f.filename}>{file(f)}{#if f.lineno}<span class="ln">:{f.lineno}</span>{/if}</span>{/if}
      </span>
      <span class="pkg" title={f.package ?? f.module}>{origin(f)}</span>
      <span class="exp">{#if hasDetail}<Icon name="chevron-down" size={13} />{/if}</span>
    </button>
    {#if open}
      <div class="detail" transition:slide={{ duration: 180 }}>
        {#if f.context_line}
          {@const first = (f.lineno ?? 0) - (f.pre_context?.length ?? 0)}
          <div class="src">
            {#each f.pre_context ?? [] as l, i}<div class="sl"><span class="n">{first + i}</span><code>{l}</code></div>{/each}
            <div class="sl cur"><span class="n">{f.lineno}</span><code>{f.context_line}</code></div>
            {#each f.post_context ?? [] as l, i}<div class="sl"><span class="n">{(f.lineno ?? 0) + i + 1}</span><code>{l}</code></div>{/each}
          </div>
        {/if}
        <dl class="facts">
          {#if f.abs_path}<dt>Path</dt><dd class="mono">{f.abs_path}</dd>{/if}
          {#if f.package}<dt>Module</dt><dd class="mono">{f.package}</dd>{/if}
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
  .st, .inner { list-style: none; margin: 0; padding: 0; }
  .st { border: 1px solid var(--line); border-radius: var(--r-lg); overflow: hidden; background: var(--canvas); }
  .fr { border-bottom: 1px solid var(--line); position: relative; }
  .st > :last-child, .inner > :last-child { border-bottom: 0; }

  .line {
    all: unset; box-sizing: border-box; display: grid; grid-template-columns: 14px minmax(0, 1fr) minmax(0, 220px) minmax(0, 170px) 16px;
    gap: 14px; align-items: center; width: 100%; min-height: 38px; padding: 7px 14px; cursor: pointer;
    transition: background 100ms var(--ease);
  }
  .line:disabled { cursor: default; }
  .line:hover:not(:disabled) { background: var(--sunk); }
  .mark { width: 6px; height: 6px; border-radius: 50%; border: 1.5px solid var(--ink-4); justify-self: center; }
  .app .mark { background: var(--ink); border-color: var(--ink); }
  .fn { font: 13px var(--mono); color: var(--ink-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .app .fn { color: var(--ink); font-weight: 600; }
  .raw .fn { color: var(--ink-4); }
  /* Without in-app frames (a native crash in the engine), every resolved frame matters equally. */
  .flat .fn { color: var(--ink); }
  .flat .raw .fn { color: var(--ink-4); }
  .flat .file { color: var(--ink-2); }
  .loc { overflow: hidden; text-align: right; white-space: nowrap; }
  .file { font: 12px var(--mono); color: var(--ink-3); overflow: hidden; text-overflow: ellipsis; }
  .ln { color: var(--ink-3); }
  .app .file { color: var(--ink); background: #fff3ec; box-shadow: inset 0 0 0 1px #ffd9c7; padding: 2px 7px; border-radius: 5px; }
  .app .ln { color: var(--signal); font-weight: 600; }
  .pkg { font-size: 12px; color: var(--ink-3); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; text-align: right; }
  .exp { color: var(--ink-4); display: grid; place-items: center; transition: transform 160ms var(--ease); }
  .open .exp { transform: rotate(180deg); color: var(--ink-2); }

  .top { background: linear-gradient(90deg, var(--crash-bg), var(--canvas) 70%); }
  .top::before { content: ''; position: absolute; left: 0; top: 0; bottom: 0; width: 3px; background: var(--crash); }
  .top .mark { border-color: var(--crash); background: var(--crash); }
  .top .line:hover:not(:disabled) { background: transparent; }

  .run { border-bottom: 1px solid var(--line); background: repeating-linear-gradient(-45deg, var(--sunk) 0 6px, #f2f2ef 6px 7px); }
  .run.open { background: var(--sunk); }
  .run > button {
    all: unset; box-sizing: border-box; display: flex; align-items: center; gap: 10px; width: 100%; padding: 7px 14px;
    font-size: 12.5px; color: var(--ink-2); cursor: pointer;
  }
  .run > button:hover { color: var(--ink); }
  .chev { display: grid; width: 14px; place-items: center; color: var(--ink-3); transition: transform 160ms var(--ease); }
  .run.open > button .chev { transform: rotate(90deg); }
  .origins { font-size: 11.5px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .inner { border-top: 1px solid var(--line); background: var(--canvas); }
  .inner .fr:last-child { border-bottom: 0; }

  .detail { padding: 2px 14px 14px 42px; }
  .src { margin: 0 0 12px; padding: 6px 0; background: #fbfbf9; border: 1px solid var(--line); border-radius: var(--r); overflow-x: auto; font: 12.5px/1.65 var(--mono); }
  .sl { display: flex; white-space: pre; min-width: max-content; }
  .sl .n { flex-shrink: 0; width: 48px; padding-right: 14px; text-align: right; color: var(--ink-4); user-select: none; }
  .sl code { font: inherit; padding-right: 16px; color: var(--ink-2); }
  .sl.cur { background: #fff1e8; box-shadow: inset 3px 0 0 var(--signal); }
  .sl.cur code { color: var(--ink); font-weight: 500; }
  .sl.cur .n { color: var(--signal); font-weight: 600; }
  .facts { display: grid; grid-template-columns: 88px minmax(0, 1fr); gap: 4px 14px; margin: 0; font-size: 12.5px; }
  .facts dt { color: var(--ink-3); }
  .facts dd { margin: 0; word-break: break-all; color: var(--ink-2); }

  @media (max-width: 900px) {
    .line { grid-template-columns: 14px minmax(0, 1fr) minmax(0, 150px) 16px; }
    .pkg { display: none; }
  }
</style>
