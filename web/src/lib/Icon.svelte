<script lang="ts">
  // A small, consistent icon set: 16px grid, 1.5px strokes, round joins.
  type Name =
    | 'issues' | 'releases' | 'settings' | 'search' | 'chevron-down' | 'chevron-right' | 'chevron-left' | 'logout'
    | 'arrow-left' | 'file' | 'check' | 'x' | 'bell' | 'key' | 'shield' | 'users' | 'token' | 'cube' | 'clock'
    | 'user' | 'cpu' | 'tag' | 'download' | 'flame' | 'undo' | 'eye-off' | 'external';
  let { name, size = 16, stroke = 1.5 }: { name: Name; size?: number; stroke?: number } = $props();
</script>

<svg width={size} height={size} viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width={stroke} stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
  {#if name === 'issues'}
    <path d="M8 1.75 14.25 13H1.75L8 1.75Z" /><path d="M8 6.25v3" /><path d="M8 11.2v.05" />
  {:else if name === 'releases'}
    <path d="M2.5 4.5 8 1.75l5.5 2.75v7L8 14.25 2.5 11.5v-7Z" /><path d="M2.5 4.5 8 7.25l5.5-2.75" /><path d="M8 7.25v7" />
  {:else if name === 'settings'}
    <path d="M2.5 4.5h6.25M11.75 4.5h1.75M2.5 11.5h1.75M7.25 11.5h6.25" /><circle cx="10.25" cy="4.5" r="1.5" /><circle cx="5.75" cy="11.5" r="1.5" />
  {:else if name === 'search'}
    <circle cx="7" cy="7" r="4.75" /><path d="m10.5 10.5 3.5 3.5" />
  {:else if name === 'chevron-down'}
    <path d="m4 6 4 4 4-4" />
  {:else if name === 'chevron-right'}
    <path d="m6 4 4 4-4 4" />
  {:else if name === 'chevron-left'}
    <path d="m10 4-4 4 4 4" />
  {:else if name === 'logout'}
    <path d="M6 2.5H3.5v11H6" /><path d="M10.5 5 13.5 8l-3 3" /><path d="M13.5 8H6.5" />
  {:else if name === 'arrow-left'}
    <path d="M13 8H3" /><path d="m7 4-4 4 4 4" />
  {:else if name === 'file'}
    <path d="M9.5 1.75H4a1 1 0 0 0-1 1v10.5a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1V5.25L9.5 1.75Z" /><path d="M9.5 1.75v3.5H13" />
  {:else if name === 'check'}
    <path d="m3 8.5 3.25 3.25L13 5" />
  {:else if name === 'x'}
    <path d="m4 4 8 8M12 4l-8 8" />
  {:else if name === 'bell'}
    <path d="M4 6.5a4 4 0 0 1 8 0c0 3.5 1.5 5 1.5 5h-11S4 10 4 6.5Z" /><path d="M6.5 13.5a1.6 1.6 0 0 0 3 0" />
  {:else if name === 'key'}
    <circle cx="5.25" cy="10.75" r="2.75" /><path d="m7.25 8.75 6-6M11 5l1.75 1.75" />
  {:else if name === 'shield'}
    <path d="M8 1.75 13 3.5v4c0 3.25-2.25 5.5-5 6.75C5.25 13 3 10.75 3 7.5v-4l5-1.75Z" />
  {:else if name === 'users'}
    <circle cx="6" cy="5.5" r="2.5" /><path d="M1.75 13.5c.5-2.25 2.25-3.5 4.25-3.5s3.75 1.25 4.25 3.5" /><path d="M10.5 3.25a2.5 2.5 0 0 1 0 4.5M12 10.25c1.1.5 1.9 1.6 2.25 3.25" />
  {:else if name === 'token'}
    <rect x="1.75" y="4.5" width="12.5" height="7" rx="1.5" /><path d="M4.75 8h.01M8 8h.01M11.25 8h.01" stroke-width="2" />
  {:else if name === 'cube'}
    <path d="M8 1.75 13.75 5v6L8 14.25 2.25 11V5L8 1.75Z" /><path d="m2.25 5 5.75 3.25L13.75 5M8 8.25v6" />
  {:else if name === 'clock'}
    <circle cx="8" cy="8" r="6.25" /><path d="M8 4.5V8l2.25 1.5" />
  {:else if name === 'user'}
    <circle cx="8" cy="5.5" r="2.75" /><path d="M2.75 14c.6-2.6 2.75-4 5.25-4s4.65 1.4 5.25 4" />
  {:else if name === 'cpu'}
    <rect x="3.5" y="3.5" width="9" height="9" rx="1.5" /><path d="M6 1.5v2M10 1.5v2M6 12.5v2M10 12.5v2M1.5 6h2M1.5 10h2M12.5 6h2M12.5 10h2" />
  {:else if name === 'tag'}
    <path d="M1.75 8.25V2.75a1 1 0 0 1 1-1h5.5l6 6-6.5 6.5-6-6Z" /><circle cx="5" cy="5" r="1" />
  {:else if name === 'download'}
    <path d="M8 2v8.5M4.5 7 8 10.5 11.5 7" /><path d="M2.5 13.5h11" />
  {:else if name === 'flame'}
    <path d="M8 14.25c2.75 0 4.75-1.9 4.75-4.5 0-3.25-3-4.5-3.5-8-1.75 1-3 3-3 4.75-1-.5-1.5-1.5-1.5-2.5-1.25 1.25-2 3-2 4.75 0 2.6 2.5 5.5 5.25 5.5Z" />
  {:else if name === 'undo'}
    <path d="M3 6.5h7a3.5 3.5 0 0 1 0 7H6.5" /><path d="M5.75 3.75 3 6.5l2.75 2.75" />
  {:else if name === 'eye-off'}
    <path d="M2 2l12 12" /><path d="M6.6 6.6a2 2 0 0 0 2.8 2.8" /><path d="M4.2 4.3C2.9 5.2 2 6.5 1.5 8c1 3 3.6 5 6.5 5 1.3 0 2.5-.4 3.5-1" /><path d="M7 3.1c.3 0 .7-.1 1-.1 2.9 0 5.5 2 6.5 5-.3.9-.7 1.7-1.3 2.4" />
  {:else if name === 'external'}
    <path d="M9.5 2.5h4v4" /><path d="M13.5 2.5 7.5 8.5" /><path d="M11.5 9.5v3a1 1 0 0 1-1 1h-7a1 1 0 0 1-1-1v-7a1 1 0 0 1 1-1h3" />
  {/if}
</svg>
