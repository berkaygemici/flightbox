import { ChevronRight } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useMemo, useState } from 'react';
import type { Frame } from '../lib/api';
import { basename, shortFunction } from '../lib/format';
import { frameOrigin, hasDetail, initiallyOpen, layoutFrames, orderFrames, runOrigins, unsymbolicated } from '../lib/frames';

const expand = {
  initial: { height: 0, opacity: 0 },
  animate: { height: 'auto', opacity: 1 },
  exit: { height: 0, opacity: 0 },
  transition: { duration: 0.22, ease: [0.22, 1, 0.36, 1] as const },
};

/**
 * A stack trace, crashing frame first. In-app frames carry the weight; runs of engine and system
 * frames fold away; the innermost in-app frame with source starts open.
 */
export function StackTrace({ frames, expandAll = false, crashed = true }: { frames: Frame[]; expandAll?: boolean; crashed?: boolean }) {
  const ordered = useMemo(() => orderFrames(frames), [frames]);
  const blocks = useMemo(() => layoutFrames(ordered, expandAll), [ordered, expandAll]);
  const flat = !ordered.some((f) => f.in_app);
  const [openRuns, setOpenRuns] = useState<Set<number>>(new Set());
  const [openFrames, setOpenFrames] = useState<Set<number>>(() => {
    const i = initiallyOpen(ordered);
    return new Set(i >= 0 ? [i] : []);
  });
  const toggle = (set: Set<number>, k: number) => {
    const n = new Set(set);
    if (n.has(k)) n.delete(k);
    else n.add(k);
    return n;
  };

  const row = (f: Frame, index: number) => {
    const open = openFrames.has(index);
    const detail = hasDetail(f);
    const file = f.filename ? basename(f.filename) : '';
    const top = index === 0;
    return (
      <li key={`f${index}`} className={`fr ${f.in_app ? 'app' : ''} ${top && crashed ? 'top' : ''} ${unsymbolicated(f) ? 'raw' : ''} ${open ? 'open' : ''}`}>
        <button className="fr-line" onClick={() => detail && setOpenFrames((s) => toggle(s, index))} aria-expanded={open} disabled={!detail}>
          <span className="fr-mark" />
          <span className="fr-fn" title={f.function ?? f.raw_function ?? ''}>
            {unsymbolicated(f) ? f.instruction_addr ?? '<unknown>' : shortFunction(f.function)}
          </span>
          <span className="fr-loc">
            {file && (
              <span className="fr-file" title={f.abs_path ?? f.filename}>
                {file}
                {f.lineno ? <span className="fr-ln">:{f.lineno}</span> : null}
              </span>
            )}
          </span>
          <span className="fr-pkg" title={f.package ?? f.module}>
            {frameOrigin(f)}
          </span>
          <span className="fr-chev">{detail && <ChevronRight size={14} />}</span>
        </button>
        <AnimatePresence initial={false}>
          {open && (
            <motion.div className="fr-detail" {...expand}>
              {f.context_line && <Source frame={f} />}
              <dl className="fr-facts">
                {f.abs_path && (
                  <>
                    <dt>Path</dt>
                    <dd className="mono">{f.abs_path}</dd>
                  </>
                )}
                {f.package && (
                  <>
                    <dt>Image</dt>
                    <dd className="mono">{f.package}</dd>
                  </>
                )}
                {f.function && f.function !== shortFunction(f.function) && (
                  <>
                    <dt>Symbol</dt>
                    <dd className="mono">{f.function}</dd>
                  </>
                )}
                {f.instruction_addr && (
                  <>
                    <dt>Address</dt>
                    <dd className="mono">{f.instruction_addr}</dd>
                  </>
                )}
                {f.trust && (
                  <>
                    <dt>Found by</dt>
                    <dd>{f.trust.replace(/_/g, ' ')}</dd>
                  </>
                )}
                {f.data?.symbolicator_status && f.data.symbolicator_status !== 'symbolicated' && (
                  <>
                    <dt>Symbols</dt>
                    <dd>{f.data.symbolicator_status.replace(/_/g, ' ')}</dd>
                  </>
                )}
              </dl>
            </motion.div>
          )}
        </AnimatePresence>
      </li>
    );
  };

  return (
    <ol className={`stack ${flat ? 'flat' : ''}`}>
      {blocks.map((b) => {
        if (b.kind === 'frame') return row(b.frame, b.index);
        const open = openRuns.has(b.id);
        const origins = runOrigins(b.frames);
        return (
          <li key={`r${b.id}`} className={`fr-run ${open ? 'open' : ''}`}>
            <button className="fr-run-btn" onClick={() => setOpenRuns((s) => toggle(s, b.id))} aria-expanded={open}>
              <span className="fr-run-chev">
                <ChevronRight size={13} />
              </span>
              <span>
                {open ? 'Hide' : 'Show'} {b.frames.length} system frames
              </span>
              {origins.length > 0 && (
                <span className="fr-run-origins mono">
                  {origins.slice(0, 3).join(' · ')}
                  {origins.length > 3 ? ` +${origins.length - 3}` : ''}
                </span>
              )}
            </button>
            <AnimatePresence initial={false}>
              {open && (
                <motion.ol className="fr-inner" {...expand}>
                  {b.frames.map(({ frame, index }) => row(frame, index))}
                </motion.ol>
              )}
            </AnimatePresence>
          </li>
        );
      })}
    </ol>
  );
}

function Source({ frame: f }: { frame: Frame }) {
  const first = (f.lineno ?? 0) - (f.pre_context?.length ?? 0);
  const lines = [...(f.pre_context ?? []), f.context_line ?? '', ...(f.post_context ?? [])];
  const cur = f.pre_context?.length ?? 0;
  return (
    <div className="src">
      {lines.map((l, i) => (
        <div key={i} className={`src-l ${i === cur ? 'cur' : ''}`}>
          <span className="src-n">{first + i}</span>
          <code>{l || ' '}</code>
        </div>
      ))}
    </div>
  );
}
