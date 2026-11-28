// Reading what an event carried: Player.log and other text, screenshots, and the scene hierarchy
// Sentry Unity attaches (view-hierarchy.json: {rendering_system, windows: [node]}, each node
// {type, tag, position, rotation, scale, active, extras, children}; sentry-unity
// src/Sentry.Unity/UnityViewHierarchyNode.cs).

import * as Dialog from '@radix-ui/react-dialog';
import { ChevronRight, Download, Search, X } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useEffect, useMemo, useRef, useState } from 'react';
import { bytes } from '../lib/format';

export interface AttachmentRef {
  id: string;
  name: string;
  type: string;
  size: number;
  mimetype: string | null;
}

type Kind = 'text' | 'image' | 'hierarchy' | 'binary';

export function attachmentKind(a: AttachmentRef): Kind {
  const n = a.name.toLowerCase();
  if (a.type === 'event.view_hierarchy' || n === 'view-hierarchy.json') return 'hierarchy';
  if (a.type === 'event.minidump' || n.endsWith('.dmp')) return 'binary';
  if (a.mimetype?.startsWith('image/') || /\.(png|jpe?g|webp|gif)$/.test(n)) return 'image';
  if (a.mimetype?.startsWith('text/') || /\.(log|txt|json|xml|csv|ini|cfg|yaml|yml)$/.test(n) || a.mimetype === 'application/json') return 'text';
  return 'binary';
}

const ERRORISH = /(exception|error|fatal|crash|failed|assert)/i;

function TextView({ text }: { text: string }) {
  const [q, setQ] = useState('');
  const [onlyErrors, setOnlyErrors] = useState(false);
  const lines = useMemo(() => text.split(/\r?\n/), [text]);
  const shown = useMemo(() => {
    const f = q.trim().toLowerCase();
    return lines.map((l, i) => ({ l, i })).filter(({ l }) => (!onlyErrors || ERRORISH.test(l)) && (!f || l.toLowerCase().includes(f)));
  }, [lines, q, onlyErrors]);
  const end = useRef<HTMLDivElement>(null);
  // Logs are read from the bottom: the crash is at the end.
  useEffect(() => end.current?.scrollIntoView({ block: 'end' }), [text]);
  return (
    <div className="av-text">
      <div className="av-bar">
        <span className="av-search">
          <Search size={13} />
          <input value={q} onChange={(e) => setQ(e.target.value)} placeholder="Filter lines" autoFocus />
        </span>
        <label className="switch">
          <input type="checkbox" checked={onlyErrors} onChange={(e) => setOnlyErrors(e.target.checked)} />
          <span className="switch-track" />
          Errors only
        </label>
        <span className="faint small">
          {shown.length === lines.length ? `${lines.length} lines` : `${shown.length} of ${lines.length} lines`}
        </span>
      </div>
      <div className="av-lines">
        {shown.slice(-5000).map(({ l, i }) => (
          <div key={i} className={`av-line ${ERRORISH.test(l) ? 'bad' : ''}`}>
            <span className="av-n">{i + 1}</span>
            <code>{l || ' '}</code>
          </div>
        ))}
        <div ref={end} />
      </div>
    </div>
  );
}

interface VhNode {
  type?: string;
  tag?: string;
  position?: string;
  rotation?: string;
  scale?: string;
  active?: string;
  extras?: string[];
  children?: VhNode[];
}

function VhRow({ node, depth }: { node: VhNode; depth: number }) {
  const kids = node.children ?? [];
  const [open, setOpen] = useState(depth < 2);
  const inactive = node.active === 'False';
  return (
    <li>
      <button className={`vh-row ${inactive ? 'inactive' : ''}`} style={{ paddingLeft: 10 + depth * 18 }} onClick={() => setOpen((o) => !o)} disabled={!kids.length && !node.extras?.length}>
        <motion.span className="vh-chev" animate={{ rotate: open ? 90 : 0 }} style={{ visibility: kids.length ? 'visible' : 'hidden' }}>
          <ChevronRight size={12} />
        </motion.span>
        <span className="vh-name">{node.type ?? 'GameObject'}</span>
        {node.tag && node.tag !== 'Untagged' && <span className="badge outline">{node.tag}</span>}
        {inactive && <span className="badge outline">inactive</span>}
        <span className="vh-comps">{(node.extras ?? []).filter((c) => c !== 'Transform').join(' · ')}</span>
        {node.position && <span className="vh-pos mono">{node.position}</span>}
      </button>
      {open && kids.length > 0 && (
        <ul>
          {kids.map((k, i) => (
            <VhRow key={i} node={k} depth={depth + 1} />
          ))}
        </ul>
      )}
    </li>
  );
}

function HierarchyView({ text }: { text: string }) {
  let data: { rendering_system?: string; windows?: VhNode[] } | null = null;
  try {
    data = JSON.parse(text);
  } catch {
    return <TextView text={text} />;
  }
  const windows = data?.windows ?? [];
  const count = (n: VhNode): number => 1 + (n.children ?? []).reduce((a, c) => a + count(c), 0);
  return (
    <div className="av-tree">
      <div className="av-bar">
        <span className="faint small">
          {data?.rendering_system ?? 'Scene'} · {windows.length} scene{windows.length === 1 ? '' : 's'} · {windows.reduce((a, w) => a + count(w) - 1, 0)} objects
        </span>
      </div>
      <ul className="vh">
        {windows.map((w, i) => (
          <VhRow key={i} node={w} depth={0} />
        ))}
      </ul>
    </div>
  );
}

export function AttachmentViewer({ attachment, url, onClose }: { attachment: AttachmentRef | null; url: string; onClose: () => void }) {
  const kind = attachment ? attachmentKind(attachment) : 'binary';
  const [text, setText] = useState<string | null>(null);
  const [blobUrl, setBlobUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!attachment) return;
    setText(null);
    setBlobUrl(null);
    setError(null);
    if (kind === 'binary') return;
    let revoke: string | null = null;
    fetch(url, { credentials: 'same-origin' })
      .then(async (r) => {
        if (!r.ok) throw new Error(`HTTP ${r.status}`);
        if (kind === 'image') {
          revoke = URL.createObjectURL(await r.blob());
          setBlobUrl(revoke);
        } else setText(await r.text());
      })
      .catch((e) => setError(String(e)));
    return () => {
      if (revoke) URL.revokeObjectURL(revoke);
    };
  }, [attachment, url, kind]);

  return (
    <Dialog.Root open={!!attachment} onOpenChange={(o) => !o && onClose()}>
      <AnimatePresence>
        {attachment && (
          <Dialog.Portal forceMount>
            <Dialog.Overlay asChild forceMount>
              <motion.div className="overlay" initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} />
            </Dialog.Overlay>
            <Dialog.Content asChild forceMount aria-describedby={undefined}>
              <motion.div className="av" initial={{ opacity: 0, y: 12, scale: 0.98 }} animate={{ opacity: 1, y: 0, scale: 1 }} exit={{ opacity: 0, scale: 0.98, transition: { duration: 0.12 } }} transition={{ type: 'spring', stiffness: 460, damping: 36 }}>
                <div className="av-head">
                  <Dialog.Title className="mono">{attachment.name}</Dialog.Title>
                  <span className="faint small">{bytes(attachment.size)}</span>
                  <a className="btn sm" href={url} download>
                    <Download size={13} /> Download
                  </a>
                  <Dialog.Close className="btn ghost icon sm" aria-label="Close">
                    <X size={16} />
                  </Dialog.Close>
                </div>
                <div className="av-body">
                  {error && <p className="login-err">Could not load it: {error}</p>}
                  {kind === 'binary' && <p className="faint av-pad">This file is binary. Download it to open it with the right tool.</p>}
                  {kind === 'image' && blobUrl && <img className="av-img" src={blobUrl} alt={attachment.name} />}
                  {kind === 'text' && text !== null && <TextView text={text} />}
                  {kind === 'hierarchy' && text !== null && <HierarchyView text={text} />}
                  {kind !== 'binary' && !error && text === null && !blobUrl && <div className="loading"><div className="spinner" /></div>}
                </div>
              </motion.div>
            </Dialog.Content>
          </Dialog.Portal>
        )}
      </AnimatePresence>
    </Dialog.Root>
  );
}
