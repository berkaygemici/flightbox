import { motion } from 'motion/react';
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { compact } from '../lib/format';

type Points = [number, number][];

/** A small bar sparkline for a row's trend. Empty buckets show as a faint baseline tick. */
export function Sparkline({ points, width = 96, height = 26, tone = 'ink' }: { points: Points; width?: number; height?: number; tone?: 'ink' | 'crash' }) {
  const n = points.length || 1;
  const max = Math.max(1, ...points.map((p) => p[1]));
  const gap = n > 30 ? 1 : 2;
  const bw = Math.max(1, (width - gap * (n - 1)) / n);
  const color = tone === 'crash' ? 'var(--crash)' : 'var(--ink-2)';
  return (
    <svg width={width} height={height} className="spark" aria-hidden="true">
      {points.map(([t, v], i) => {
        const h = v === 0 ? 1.5 : Math.max(2.5, (v / max) * (height - 2));
        return (
          <rect
            key={t}
            x={i * (bw + gap)}
            y={height - h}
            width={bw}
            height={h}
            rx={Math.min(1.5, bw / 2)}
            fill={v === 0 ? 'var(--line-2)' : color}
            opacity={v === 0 ? 1 : 0.35 + 0.65 * (v / max)}
          />
        );
      })}
    </svg>
  );
}

function useWidth<T extends HTMLElement>(): [React.RefObject<T | null>, number] {
  const ref = useRef<T>(null);
  const [w, setW] = useState(0);
  useLayoutEffect(() => {
    if (!ref.current) return;
    setW(ref.current.clientWidth);
    const ro = new ResizeObserver(([e]) => setW(e.contentRect.width));
    ro.observe(ref.current);
    return () => ro.disconnect();
  }, []);
  return [ref, w];
}

function niceMax(v: number): number {
  if (v <= 4) return 4;
  const p = 10 ** Math.floor(Math.log10(v));
  for (const m of [1, 2, 2.5, 5, 10]) if (m * p >= v) return m * p;
  return 10 * p;
}

export interface Series {
  key: string;
  label: string;
  color: string;
  points: Points;
}

/**
 * Stacked bars over time with a hover readout. The first series is the base (all events), later
 * series are drawn as the part of it they make up (crashes), so nothing is counted twice.
 */
export function TimeChart({ series, height = 180, bucket, stacked = false }: { series: Series[]; height?: number; bucket: number; stacked?: boolean }) {
  const [ref, width] = useWidth<HTMLDivElement>();
  const [hover, setHover] = useState<number | null>(null);
  const base = series[0]?.points ?? [];
  const n = base.length;
  const totals = base.map((_, i) => (stacked ? series.reduce((a, s) => a + (s.points[i]?.[1] ?? 0), 0) : base[i][1]));
  const max = niceMax(Math.max(1, ...totals));
  const padL = 34;
  const padB = 22;
  const plotW = Math.max(0, width - padL);
  const plotH = height - padB;
  const step = n ? plotW / n : 0;
  const bw = Math.max(2, Math.min(28, step * 0.62));
  const ticks = [0, max / 2, max];
  const labelEvery = Math.max(1, Math.ceil(n / Math.max(1, Math.floor(plotW / 74))));
  const fmt = (t: number) => {
    const d = new Date(t * 1000);
    return bucket < 86400 ? d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', hour12: false }) : d.toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
  };
  const [mounted, setMounted] = useState(false);
  useEffect(() => setMounted(true), []);

  return (
    <div ref={ref} className="tchart" style={{ height }} onMouseLeave={() => setHover(null)}>
      {width > 0 && (
        <svg width={width} height={height}>
          {ticks.map((t) => {
            const y = plotH - (t / max) * (plotH - 8);
            return (
              <g key={t}>
                <line x1={padL} x2={width} y1={y} y2={y} stroke={t === 0 ? 'var(--line-2)' : 'var(--line)'} strokeDasharray={t === 0 ? undefined : '2 4'} />
                <text x={padL - 10} y={y + 3.5} textAnchor="end" className="tchart-ax">
                  {compact(t)}
                </text>
              </g>
            );
          })}
          {base.map(([t], i) => {
            const x = padL + i * step + (step - bw) / 2;
            const hFor = (val: number) => (val / max) * (plotH - 8);
            const hovered = hover === i;
            const dim = hover !== null && !hovered;
            // Stacked: each series sits on the ones before it. Otherwise the first series is the
            // whole and later ones are drawn from the baseline as the part of it they make up.
            let acc = 0;
            const bars = series.map((s, k) => {
              const v = s.points[i]?.[1] ?? 0;
              const y0 = stacked ? acc : 0;
              if (stacked) acc += v;
              return { key: s.key, color: s.color, v, y0, k };
            });
            return (
              <g key={t} opacity={dim ? 0.45 : 1} style={{ transition: 'opacity .15s' }}>
                {bars.map((b) => {
                  if (b.v <= 0) return null;
                  const h = Math.max(2, hFor(b.v));
                  const y = plotH - hFor(b.y0) - h;
                  return (
                    <motion.rect
                      key={b.key}
                      x={x}
                      width={bw}
                      rx={Math.min(3, bw / 3)}
                      fill={b.color}
                      initial={mounted ? false : { height: 0, y: plotH - hFor(b.y0) }}
                      animate={{ height: h, y }}
                      transition={{ duration: 0.55, ease: [0.22, 1, 0.36, 1], delay: mounted ? 0 : Math.min(0.4, i * 0.012) + b.k * 0.06 }}
                    />
                  );
                })}
                {i % labelEvery === 0 && (
                  <text x={padL + i * step + step / 2} y={height - 5} textAnchor="middle" className="tchart-ax">
                    {fmt(t)}
                  </text>
                )}
                <rect x={padL + i * step} y={0} width={step} height={plotH} fill="transparent" onMouseEnter={() => setHover(i)} />
              </g>
            );
          })}
        </svg>
      )}
      {hover !== null && base[hover] && (
        <div className="tchart-tip" style={{ left: Math.min(width - 160, Math.max(0, padL + hover * step + step / 2 - 80)) }}>
          <div className="tchart-tip-t">{bucket < 86400 ? new Date(base[hover][0] * 1000).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit', hour12: false }) : new Date(base[hover][0] * 1000).toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric' })}</div>
          {series.map((s) => (
            <div key={s.key} className="tchart-tip-r">
              <span className="sw" style={{ background: s.color }} />
              <span>{s.label}</span>
              <b className="num">{(s.points[hover]?.[1] ?? 0).toLocaleString()}</b>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
