<script lang="ts">
  // Bars of event counts. The newest bucket is on the right; the tallest bar fills the height.
  let { points, width = 96, height = 24, color = 'var(--text-3)', highlight = 'var(--text-2)' }: {
    points: [number, number][];
    width?: number;
    height?: number;
    color?: string;
    highlight?: string;
  } = $props();

  const max = $derived(Math.max(1, ...points.map((p) => p[1])));
  const gap = 1;
  const bw = $derived(points.length ? (width - gap * (points.length - 1)) / points.length : 0);
</script>

<svg {width} {height} viewBox="0 0 {width} {height}" aria-hidden="true">
  {#each points as [ts, v], i (ts)}
    {@const h = v === 0 ? 1 : Math.max(2, (v / max) * height)}
    <rect
      x={i * (bw + gap)}
      y={height - h}
      width={bw}
      height={h}
      rx="1"
      fill={v === 0 ? 'var(--line)' : i === points.length - 1 ? highlight : color}
    />
  {/each}
</svg>
