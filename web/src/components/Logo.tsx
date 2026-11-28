// The mark: a black box (the squircle) holding a flight path that climbs into its last recorded
// point (the orange ring). That point is what flightbox keeps when a game goes down.

import { motion } from 'motion/react';
import { useId } from 'react';

const SQUIRCLE =
  'M32 16 31.94 22.6 31.76 24.89 31.46 26.54 31.03 27.84 30.47 28.89 29.76 29.76 28.89 30.47 27.84 31.03 26.54 31.46 24.89 31.76 22.6 31.94 16 32 9.4 31.94 7.11 31.76 5.46 31.46 4.16 31.03 3.11 30.47 2.24 29.76 1.53 28.89 0.97 27.84 0.54 26.54 0.24 24.89 0.06 22.6 0 16 0.06 9.4 0.24 7.11 0.54 5.46 0.97 4.16 1.53 3.11 2.24 2.24 3.11 1.53 4.16 0.97 5.46 0.54 7.11 0.24 9.4 0.06 16 0 22.6 0.06 24.89 0.24 26.54 0.54 27.84 0.97 28.89 1.53 29.76 2.24 30.47 3.11 31.03 4.16 31.46 5.46 31.76 7.11 31.94 9.4Z';
const TRACE = 'M6.2 23.2C11.6 23.2 12.4 11.6 18.6 11.6';

interface Props {
  size?: number;
  /** Draw the trace in and land the ring (sign-in screen). */
  animate?: boolean;
  /** Changing this value sends one ping from the ring: new data arrived. */
  ping?: number;
}

export function Mark({ size = 28, animate = false, ping }: Props) {
  const id = useId().replace(/:/g, '');
  const ink = `ink${id}`;
  const fade = `fade${id}`;
  return (
    <svg width={size} height={size} viewBox="0 0 32 32" aria-hidden="true" style={{ overflow: 'visible' }}>
      <defs>
        <linearGradient id={ink} x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stopColor="#2b2b30" />
          <stop offset="1" stopColor="#121214" />
        </linearGradient>
        <linearGradient id={fade} gradientUnits="userSpaceOnUse" x1="6" y1="23" x2="19" y2="11">
          <stop offset="0" stopColor="#fff" stopOpacity="0" />
          <stop offset=".55" stopColor="#fff" stopOpacity=".95" />
          <stop offset="1" stopColor="#fff" />
        </linearGradient>
      </defs>
      <path d={SQUIRCLE} fill={`url(#${ink})`} />
      <motion.path
        d={TRACE}
        fill="none"
        stroke={`url(#${fade})`}
        strokeWidth={2.2}
        strokeLinecap="round"
        initial={animate ? { pathLength: 0 } : false}
        animate={{ pathLength: 1 }}
        transition={{ duration: 0.9, ease: [0.65, 0, 0.35, 1], delay: 0.15 }}
      />
      <motion.circle
        cx={22.4}
        cy={11.6}
        r={3.1}
        fill="none"
        stroke="#ff5b1f"
        strokeWidth={2.2}
        initial={animate ? { scale: 0, opacity: 0 } : false}
        animate={{ scale: 1, opacity: 1 }}
        transition={{ type: 'spring', stiffness: 420, damping: 16, delay: animate ? 0.95 : 0 }}
        style={{ transformOrigin: '22.4px 11.6px' }}
      />
      {ping !== undefined && ping > 0 && (
        <motion.circle
          key={ping}
          cx={22.4}
          cy={11.6}
          r={3.1}
          fill="none"
          stroke="#ff5b1f"
          strokeWidth={1.4}
          initial={{ scale: 1, opacity: 0.9 }}
          animate={{ scale: 3.2, opacity: 0 }}
          transition={{ duration: 1.1, ease: 'easeOut' }}
          style={{ transformOrigin: '22.4px 11.6px' }}
        />
      )}
    </svg>
  );
}

export function Logo({ size = 24, ping }: { size?: number; ping?: number }) {
  return (
    <span style={{ display: 'inline-flex', alignItems: 'center', gap: Math.round(size * 0.36) }}>
      <Mark size={size} ping={ping} />
      <span style={{ fontWeight: 620, fontSize: size * 0.7, letterSpacing: '-0.025em', color: 'var(--ink)' }}>flightbox</span>
    </span>
  );
}
