<script lang="ts">
  // The mark: a flight recorder's orange box with the trace it keeps.
  let { size = 22 }: { size?: number } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 24 24" aria-hidden="true">
  <rect x="1" y="1" width="22" height="22" rx="6" fill="var(--signal)" />
  <path d="M5 13.5h3l1.75-4.5 3 8 2-5.5 1.25 2H19" fill="none" stroke="#fff" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" />
</svg>
