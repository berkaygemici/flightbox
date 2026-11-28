// Formatting helpers: compact, consistent, no surprises.

export function ago(iso: string | null | undefined, now = Date.now()): string {
  if (!iso) return '—';
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return '—';
  const s = Math.max(0, Math.round((now - t) / 1000));
  if (s < 45) return 'just now';
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m ago`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h}h ago`;
  const d = Math.round(h / 24);
  if (d < 30) return `${d}d ago`;
  const mo = Math.round(d / 30);
  if (mo < 12) return `${mo}mo ago`;
  return `${Math.round(mo / 12)}y ago`;
}

export function dateTime(iso: string | null | undefined): string {
  if (!iso) return '—';
  const d = new Date(iso);
  return d.toLocaleString(undefined, { year: 'numeric', month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

export function compact(n: number | string): string {
  const v = typeof n === 'string' ? Number(n) : n;
  if (!Number.isFinite(v)) return String(n);
  if (v < 1000) return String(v);
  if (v < 10_000) return `${(v / 1000).toFixed(1).replace(/\.0$/, '')}k`;
  if (v < 1_000_000) return `${Math.round(v / 1000)}k`;
  return `${(v / 1_000_000).toFixed(1).replace(/\.0$/, '')}M`;
}

export function percent(v: number | null | undefined, digits = 2): string {
  if (v === null || v === undefined) return '—';
  if (v >= 100) return '100%';
  return `${v.toFixed(digits)}%`;
}

export function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
  return `${(n / 1024 / 1024 / 1024).toFixed(1)} GB`;
}

/** Splits "Type: value" titles for display. */
export function splitTitle(title: string, metadataType?: string): { type: string; value: string } {
  // Only errors have a type; a log message like "crashlab: door lost" stays whole.
  if (metadataType && title.startsWith(`${metadataType}: `)) {
    return { type: metadataType, value: dropRepeat(metadataType, title.slice(metadataType.length + 2)) };
  }
  if (metadataType && title === metadataType) return { type: metadataType, value: '' };
  return { type: '', value: title };
}

/** A native value often repeats its type ("Fatal Error: EXCEPTION_ACCESS_VIOLATION / 0x…"); that says nothing new. */
export function dropRepeat(type: string, value: string): string {
  return type && value.includes(type) ? '' : value;
}

/** A culprit with C++ parameter lists trimmed: `Foo::Bar(int, char*) (file.cpp)` → `Foo::Bar (file.cpp)`. */
export function shortCulprit(c: string): string {
  const m = /^(.*?)(\s\([^()]*\.[a-z]+\))?$/i.exec(c);
  if (!m) return c;
  return shortFunction(m[1]) + (m[2] ?? '');
}

/** Short type name: `System.InvalidOperationException` → `InvalidOperationException`. */
export function shortType(t: string): string {
  if (t.includes(' / ') || !t.includes('.')) return t;
  return t.split('.').pop() ?? t;
}

/** The last path segment, for packages and modules. */
export function basename(p: string | undefined): string {
  if (!p) return '';
  return p.replace(/\\/g, '/').split('/').pop() ?? p;
}

/** Drops C++ parameter lists for a compact function name (full name stays in the title attr). */
export function shortFunction(f: string | undefined): string {
  if (!f) return '<unknown>';
  if (f.startsWith('-[') || f.startsWith('+[')) return f;
  let depth = 0;
  for (let i = f.length - 1; i >= 0; i--) {
    if (f[i] === ')') depth++;
    else if (f[i] === '(') {
      depth--;
      if (depth === 0 && i > 0) return f.slice(0, i);
    }
  }
  return f;
}
