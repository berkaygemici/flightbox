// The issue search box with Sentry-style suggestions: search keys first (`is:`, `release:`, tag
// names), then values for the key being typed (built-in ones, or the project's tag values).

import { useQuery } from '@tanstack/react-query';
import { Search, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { forwardRef, useEffect, useMemo, useRef, useState } from 'react';
import { api } from '../lib/api';
import { useProject } from '../lib/project';

interface Suggestion {
  /** What replaces the token being typed. */
  insert: string;
  label: string;
  hint?: string;
  /** Applying a key keeps the box open for its value. */
  isKey?: boolean;
}

const KEYS: [string, string][] = [
  ['is', 'state: unresolved, regressed, crash…'],
  ['level', 'fatal, error, warning, info'],
  ['release', 'a release, or latest'],
  ['firstRelease', 'the release it first appeared in'],
  ['environment', 'demo, production…'],
  ['assigned', 'me, none, or a member'],
  ['priority', 'high, medium, low'],
  ['age', 'first seen within, e.g. -24h'],
  ['lastSeen', 'last seen within, e.g. -1h'],
  ['timesSeen', 'event count, e.g. >100'],
  ['userCount', 'players, e.g. >10'],
  ['has', 'has a tag'],
  ['issue', 'a short id'],
];

const VALUES: Record<string, [string, string?][]> = {
  is: [['unresolved'], ['resolved'], ['ignored'], ['regressed', 'came back'], ['escalating'], ['new'], ['ongoing'], ['crash', 'the game crashed'], ['assigned'], ['unassigned']],
  level: [['fatal'], ['error'], ['warning'], ['info'], ['debug']],
  priority: [['high'], ['medium'], ['low']],
  assigned: [['me'], ['none']],
  age: [['-1h', 'last hour'], ['-24h', 'last day'], ['-7d', 'last week'], ['-30d', 'last month']],
  lastSeen: [['-1h', 'last hour'], ['-24h', 'last day'], ['-7d', 'last week']],
  timesSeen: [['>10'], ['>100'], ['>1000']],
  userCount: [['>1'], ['>10'], ['>100']],
};

/** The token under the cursor: `[start, end)` in the text, its key (if any) and the value part. */
export function tokenAt(text: string, pos: number): { start: number; end: number; neg: boolean; key: string | null; value: string } {
  let start = pos;
  let quoted = false;
  for (let i = 0; i < pos; i++) if (text[i] === '"') quoted = !quoted;
  while (start > 0 && (quoted || text[start - 1] !== ' ')) {
    if (text[start - 1] === '"') quoted = !quoted;
    start--;
  }
  let end = pos;
  while (end < text.length && text[end] !== ' ') end++;
  let tok = text.slice(start, end);
  const neg = tok.startsWith('!');
  if (neg) tok = tok.slice(1);
  const i = tok.indexOf(':');
  return i < 0 ? { start, end, neg, key: null, value: tok } : { start, end, neg, key: tok.slice(0, i), value: tok.slice(i + 1).replace(/^"|"$/g, '') };
}

const quote = (v: string) => (/[\s"]/.test(v) ? `"${v.replace(/"/g, '\\"')}"` : v);

export const IssueSearch = forwardRef<HTMLInputElement, { value: string; onSearch: (q: string) => void }>(function IssueSearch({ value, onSearch }, ref) {
  const { api: p } = useProject();
  const [text, setText] = useState(value);
  const [pos, setPos] = useState(0);
  const [open, setOpen] = useState(false);
  const [sel, setSel] = useState(0);
  // Enter takes a suggestion only after the arrows picked one; otherwise it searches.
  const [picked, setPicked] = useState(false);
  const inner = useRef<HTMLInputElement | null>(null);
  useEffect(() => setText(value), [value]);

  const tok = tokenAt(text, pos);
  const tags = useQuery({ queryKey: ['tag-keys', p], queryFn: () => api.get<{ key: string; totalValues: number }[]>(`${p}/tags/`), enabled: open, staleTime: 60_000 });
  const tagKey = tok.key === 'release' || tok.key === 'firstRelease' ? 'release' : tok.key === 'has' ? null : tok.key;
  const needsRemote = !!tagKey && !(tagKey in VALUES);
  const values = useQuery({
    queryKey: ['tag-values', p, tagKey, tok.value],
    queryFn: () => api.get<{ value: string; count: number }[]>(`${p}/tags/${encodeURIComponent(tagKey!)}/values/?query=${encodeURIComponent(tok.value)}`),
    enabled: open && needsRemote,
    staleTime: 30_000,
  });

  const suggestions: Suggestion[] = useMemo(() => {
    const v = tok.value.toLowerCase();
    if (tok.key === null) {
      const builtIn = KEYS.filter(([k]) => k.toLowerCase().startsWith(v)).map(([k, h]) => ({ insert: `${k}:`, label: `${k}:`, hint: h, isKey: true }));
      const known = new Set(KEYS.map(([k]) => k));
      const tagKeys = (tags.data ?? [])
        .filter((t) => !known.has(t.key) && t.key.toLowerCase().includes(v))
        .slice(0, 8)
        .map((t) => ({ insert: `${t.key}:`, label: `${t.key}:`, hint: `tag · ${t.totalValues.toLocaleString()} events`, isKey: true }));
      return v ? [...builtIn, ...tagKeys] : builtIn;
    }
    if (tok.key === 'has') return (tags.data ?? []).filter((t) => t.key.toLowerCase().includes(v)).slice(0, 10).map((t) => ({ insert: `has:${t.key}`, label: t.key }));
    const fixed = VALUES[tok.key];
    if (fixed) return fixed.filter(([x]) => x.toLowerCase().startsWith(v)).map(([x, h]) => ({ insert: `${tok.key}:${x}`, label: x, hint: h }));
    const remote = (values.data ?? []).slice(0, 10).map((r) => ({ insert: `${tok.key}:${quote(r.value)}`, label: r.value, hint: `${r.count.toLocaleString()} events` }));
    if (tok.key === 'release' && 'latest'.startsWith(v)) remote.unshift({ insert: 'release:latest', label: 'latest', hint: 'the newest release' });
    return remote;
  }, [tok.key, tok.value, tags.data, values.data]);

  useEffect(() => {
    setSel(0);
    setPicked(false);
  }, [tok.key, tok.value]);

  function apply(s: Suggestion) {
    const before = text.slice(0, tok.start) + (tok.neg ? '!' : '');
    const after = text.slice(tok.end).replace(/^ /, '');
    const ins = s.isKey ? s.insert : `${s.insert} `;
    const next = `${before}${ins}${after}`;
    setText(next);
    const caret = before.length + ins.length;
    setPos(caret);
    requestAnimationFrame(() => inner.current?.setSelectionRange(caret, caret));
    if (!s.isKey && !after.trim()) {
      // A finished value: search right away, as picking a value in Sentry does.
      setOpen(false);
      onSearch(next.trim());
    }
  }

  const show = open && suggestions.length > 0;
  return (
    <form
      className="search"
      onSubmit={(e) => {
        e.preventDefault();
        setOpen(false);
        onSearch(text.trim());
        inner.current?.blur();
      }}
    >
      <Search size={15} className="search-ic" />
      <input
        ref={(el) => {
          inner.current = el;
          if (typeof ref === 'function') ref(el);
          else if (ref) ref.current = el;
        }}
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          setPos(e.target.selectionStart ?? e.target.value.length);
          setOpen(true);
        }}
        onFocus={(e) => {
          setPos(e.target.selectionStart ?? text.length);
          setOpen(true);
        }}
        onBlur={() => setTimeout(() => setOpen(false), 120)}
        onSelect={(e) => setPos((e.target as HTMLInputElement).selectionStart ?? 0)}
        onKeyDown={(e) => {
          if (e.key === 'Escape') {
            if (show) setOpen(false);
            else {
              setText(value);
              e.currentTarget.blur();
            }
          } else if (show && e.key === 'ArrowDown') {
            e.preventDefault();
            setSel((s) => (picked ? (s + 1) % suggestions.length : 0));
            setPicked(true);
          } else if (show && e.key === 'ArrowUp') {
            e.preventDefault();
            setSel((s) => (s - 1 + suggestions.length) % suggestions.length);
            setPicked(true);
          } else if (show && (e.key === 'Tab' || (e.key === 'Enter' && picked)) && suggestions[sel]) {
            e.preventDefault();
            apply(suggestions[sel]);
          }
        }}
        placeholder="Search  ·  release:1.2  os.name:Windows  is:crash"
        spellCheck={false}
        autoComplete="off"
        role="combobox"
        aria-expanded={show}
        aria-controls="search-suggest"
      />
      {value ? (
        <button type="button" className="search-clear" aria-label="Clear search" onClick={() => onSearch('')}>
          <X size={14} />
        </button>
      ) : (
        <span className="kbd">/</span>
      )}
      <AnimatePresence>
        {show && (
          <motion.ul id="search-suggest" role="listbox" className="suggest" initial={{ opacity: 0, y: -4 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0, transition: { duration: 0.08 } }}>
            {suggestions.map((s, i) => (
              <li
                key={s.insert}
                role="option"
                aria-selected={i === sel && picked}
                className={i === sel && picked ? 'on' : ''}
                onMouseEnter={() => {
                  setSel(i);
                  setPicked(true);
                }}
                onMouseDown={(e) => {
                  e.preventDefault();
                  apply(s);
                }}
              >
                <span className="mono">{s.label}</span>
                {s.hint && <span className="faint small">{s.hint}</span>}
              </li>
            ))}
            <li className="suggest-foot faint small" aria-hidden>
              <span className="skey">↑</span>
              <span className="skey">↓</span> pick · <span className="skey">tab</span> apply · <span className="skey">↵</span> search
            </li>
          </motion.ul>
        )}
      </AnimatePresence>
    </form>
  );
});
