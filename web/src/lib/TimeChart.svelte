<script lang="ts">
  // Events over time with crashes stacked on top in red: the one chart worth reading on the
  // issues page. Hover shows the bucket's numbers.
  import { compact } from './format';

  let { events, crashes, height = 112, bucket = 3600 }: {
    events: [number, number][];
    crashes: [number, number][];
    height?: number;
    bucket?: number;
  } = $props();

  let width = $state(600);
  let hover = $state<number | null>(null);

  const rows = $derived(events.map(([ts, n], i) => ({ ts, total: n, crash: crashes[i]?.[1] ?? 0 })));
  const max = $derived(Math.max(1, ...rows.map((r) => r.total)));
  // A rounded top for the axis label: 1, 2, 5, 10, 20, 50 ...
  const top = $derived.by(() => {
    const m = max;
    const p = Math.pow(10, Math.floor(Math.log10(m)));
    for (const f of [1, 2, 5, 10]) if (f * p >= m) return f * p;
    return m;
  });
  const plotH = $derived(height - 22);
  const gap = $derived(rows.length > 40 ? 2 : 3);
  const bw = $derived(rows.length ? Math.max(1, (width - 36 - gap * (rows.length - 1)) / rows.length) : 0);

  function label(ts: number): string {
    const d = new Date(ts * 1000);
    if (bucket >= 86400) return d.toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
    return d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  }
  const ticks = $derived.by(() => {
    if (!rows.length) return [];
    const step = Math.max(1, Math.round(rows.length / 6));
    const out: number[] = [];
    for (let i = rows.length - 1; i >= 0; i -= step) out.push(i);
    return out;
  });
</script>

<div class="chart" bind:clientWidth={width} style:height="{height}px" role="img" aria-label="Events over time">
  <svg {width} {height}>
    {#each [0, 0.5, 1] as f}
      <line x1="0" x2={width - 36} y1={plotH - f * plotH + 0.5} y2={plotH - f * plotH + 0.5} class="grid" class:base={f === 0} />
    {/each}
    <text x={width - 30} y={8} class="ax">{compact(top)}</text>
    <text x={width - 30} y={plotH - plotH / 2 + 4} class="ax">{compact(top / 2)}</text>
    <text x={width - 30} y={plotH + 4} class="ax">0</text>

    {#each rows as r, i (r.ts)}
      {@const x = i * (bw + gap)}
      {@const hTotal = (r.total / top) * plotH}
      {@const hCrash = (r.crash / top) * plotH}
      <g class="bar" class:dim={hover !== null && hover !== i}>
        <rect x={x - gap / 2} y="0" width={bw + gap} height={plotH} fill="transparent" onmouseenter={() => (hover = i)} onmouseleave={() => (hover = null)} role="presentation" />
        {#if r.total > r.crash}
          <rect x={x} y={plotH - hTotal} width={bw} height={Math.max(2, hTotal - hCrash)} rx="1.5" class="ev" />
        {/if}
        {#if r.crash > 0}
          <rect x={x} y={plotH - hCrash} width={bw} height={Math.max(2, hCrash)} rx="1.5" class="cr" />
        {/if}
      </g>
    {/each}
    {#each ticks as i}
      <text x={i * (bw + gap) + bw / 2} y={height - 4} class="ax" text-anchor="middle">{label(rows[i].ts)}</text>
    {/each}
  </svg>
  {#if hover !== null && rows[hover]}
    {@const r = rows[hover]}
    <div class="tip" style:left="{Math.min(width - 170, Math.max(0, hover * (bw + gap) - 70))}px">
      <div class="tip-t">{bucket >= 86400 ? new Date(r.ts * 1000).toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric' }) : `${label(r.ts)} – ${label(r.ts + bucket)}`}</div>
      <div class="tip-r"><span class="sw ev"></span>Events<b>{r.total}</b></div>
      <div class="tip-r"><span class="sw cr"></span>Crashes<b>{r.crash}</b></div>
    </div>
  {/if}
</div>

<style>
  .chart { position: relative; width: 100%; }
  svg { display: block; overflow: visible; }
  .grid { stroke: var(--line); stroke-dasharray: 2 3; }
  .grid.base { stroke: var(--line-2); stroke-dasharray: none; }
  .ax { font: 500 10.5px var(--mono); fill: var(--ink-3); }
  .ev { fill: #2c2e33; }
  .cr { fill: var(--crash); }
  .bar { transition: opacity 120ms var(--ease); }
  .bar.dim { opacity: 0.35; }
  .bar rect { transition: y 400ms var(--ease), height 400ms var(--ease); }
  .tip {
    position: absolute; top: -6px; width: 170px; padding: 8px 10px; background: var(--ink); color: #fff; border-radius: 8px;
    font-size: 12px; pointer-events: none; box-shadow: var(--pop); transform: translateY(-100%);
  }
  .tip-t { color: #b9bbc2; font-size: 11.5px; margin-bottom: 4px; }
  .tip-r { display: flex; align-items: center; gap: 7px; }
  .tip-r b { margin-left: auto; font-family: var(--mono); font-weight: 600; }
  .sw { width: 8px; height: 8px; border-radius: 2px; }
  .sw.ev { background: #9a9ca3; }
  .sw.cr { background: #ff5a66; }
</style>
