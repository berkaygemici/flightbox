<script lang="ts">
  // A compact trend: one bar per bucket, newest on the right. Empty buckets show as a baseline
  // tick so the time axis stays readable even when nothing happened.
  let { points, width = 96, height = 24, tone = 'ink' }: {
    points: [number, number][];
    width?: number;
    height?: number;
    tone?: 'ink' | 'crash';
  } = $props();

  const max = $derived(Math.max(1, ...points.map((p) => p[1])));
  const gap = $derived(points.length > 20 ? 1.5 : 2);
  const bw = $derived(points.length ? (width - gap * (points.length - 1)) / points.length : 0);
  const fill = $derived(tone === 'crash' ? 'var(--crash)' : 'var(--ink-2)');
</script>

<svg {width} {height} viewBox="0 0 {width} {height}" aria-hidden="true" class="spark">
  {#each points as [ts, v], i (ts)}
    {@const h = v === 0 ? 1.5 : Math.max(3, (v / max) * height)}
    <rect x={i * (bw + gap)} y={height - h} width={Math.max(1, bw)} height={h} rx={Math.min(1.5, bw / 2)} fill={v === 0 ? 'var(--line-2)' : fill} opacity={v === 0 ? 1 : 0.35 + 0.65 * (v / max)} />
  {/each}
</svg>

<style>
  .spark { display: block; overflow: visible; }
</style>
