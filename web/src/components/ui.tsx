import * as DM from '@radix-ui/react-dropdown-menu';
import * as TT from '@radix-ui/react-tooltip';
import { animate, motion, useMotionValue, useTransform } from 'motion/react';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { compact } from '../lib/format';

// ---- Tooltip -------------------------------------------------------------------------------

export function Tip({ label, kbd, children, side = 'top' }: { label: ReactNode; kbd?: string; children: ReactNode; side?: 'top' | 'bottom' | 'left' | 'right' }) {
  if (!label) return <>{children}</>;
  return (
    <TT.Root>
      <TT.Trigger asChild>{children}</TT.Trigger>
      <TT.Portal>
        <TT.Content className="tooltip" side={side} sideOffset={6} collisionPadding={8}>
          {label}
          {kbd && <span className="kbd">{kbd}</span>}
        </TT.Content>
      </TT.Portal>
    </TT.Root>
  );
}

// ---- Menus ---------------------------------------------------------------------------------

/** `noReturnFocus`: when an item opens a dialog, the menu must not pull focus back to its trigger. */
export function Menu({ trigger, children, align = 'end', width, noReturnFocus }: { trigger: ReactNode; children: ReactNode; align?: 'start' | 'end' | 'center'; width?: number; noReturnFocus?: boolean }) {
  return (
    <DM.Root modal={false}>
      <DM.Trigger asChild>{trigger}</DM.Trigger>
      <DM.Portal>
        <DM.Content className="menu" align={align} sideOffset={6} collisionPadding={8} style={width ? { width } : undefined} onCloseAutoFocus={noReturnFocus ? (e) => e.preventDefault() : undefined}>
          {children}
        </DM.Content>
      </DM.Portal>
    </DM.Root>
  );
}

export function MenuItem({ children, onSelect, hint, icon, disabled }: { children: ReactNode; onSelect?: () => void; hint?: ReactNode; icon?: ReactNode; disabled?: boolean }) {
  return (
    <DM.Item className="menu-item" onSelect={onSelect} disabled={disabled}>
      {icon}
      <span>{children}</span>
      {hint !== undefined && <span className="hint">{hint}</span>}
    </DM.Item>
  );
}
export const MenuLabel = ({ children }: { children: ReactNode }) => <DM.Label className="menu-label">{children}</DM.Label>;
export const MenuSep = () => <DM.Separator className="menu-sep" />;

/** A compact select built on the menu: a button showing the current value, options with a check. */
export function Picker<V extends string>({
  value,
  options,
  onChange,
  icon,
  label,
  width,
}: {
  value: V;
  options: { value: V; label: string }[];
  onChange: (v: V) => void;
  icon?: ReactNode;
  label?: string;
  width?: number;
}) {
  const cur = options.find((o) => o.value === value) ?? options[0];
  return (
    <Menu
      width={width ?? 200}
      trigger={
        <button className="btn sm picker" aria-label={label}>
          {icon}
          <span>{cur?.label}</span>
          <svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" className="picker-chev">
            <path d="m4.5 6.5 3.5 3.5 3.5-3.5" />
          </svg>
        </button>
      }
    >
      {label && <MenuLabel>{label}</MenuLabel>}
      {options.map((o) => (
        <MenuItem key={o.value} onSelect={() => onChange(o.value)} hint={o.value === value ? <CheckIcon /> : undefined}>
          {o.label}
        </MenuItem>
      ))}
    </Menu>
  );
}

const CheckIcon = () => (
  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="var(--ink)" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round">
    <path d="m3.5 8.5 3 3 6-7" />
  </svg>
);

/** A checkbox that draws its tick. */
export function Check({ checked, onChange, label, indeterminate }: { checked: boolean; onChange: (v: boolean) => void; label?: string; indeterminate?: boolean }) {
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={indeterminate ? 'mixed' : checked}
      aria-label={label}
      className={`check ${checked || indeterminate ? 'on' : ''}`}
      onClick={(e) => {
        e.stopPropagation();
        e.preventDefault();
        onChange(!checked);
      }}
    >
      <svg width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="#fff" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round">
        {indeterminate ? (
          <motion.path d="M3 6h6" initial={{ pathLength: 0 }} animate={{ pathLength: 1 }} transition={{ duration: 0.15 }} />
        ) : (
          checked && <motion.path d="M2.6 6.3 4.9 8.5 9.4 3.6" initial={{ pathLength: 0 }} animate={{ pathLength: 1 }} transition={{ duration: 0.18, ease: 'easeOut' }} />
        )}
      </svg>
    </button>
  );
}

// ---- Numbers -------------------------------------------------------------------------------

/**
 * A number that rolls to its new value when it changes (a count going up during a live refresh)
 * and briefly lights up, so the eye catches what moved.
 */
export function Ticker({ value, format = compact, className }: { value: number; format?: (n: number) => string; className?: string }) {
  const mv = useMotionValue(value);
  const text = useTransform(mv, (v) => format(Math.round(v)));
  const prev = useRef(value);
  const [bump, setBump] = useState(0);
  useEffect(() => {
    if (prev.current === value) return;
    const up = value > prev.current;
    prev.current = value;
    const c = animate(mv, value, { duration: 0.7, ease: [0.22, 1, 0.36, 1] });
    if (up) setBump((b) => b + 1);
    return () => c.stop();
  }, [value, mv]);
  return (
    <motion.span key={bump} className={`num ${bump ? 'tick-bump' : ''} ${className ?? ''}`}>
      {text}
    </motion.span>
  );
}

// ---- States --------------------------------------------------------------------------------

export function Empty({ title, children, icon, action }: { title: string; children?: ReactNode; icon?: ReactNode; action?: ReactNode }) {
  return (
    <div className="empty-state">
      {icon && <div className="empty-icon">{icon}</div>}
      <div className="empty-title">{title}</div>
      {children && <div className="empty-body">{children}</div>}
      {action && <div style={{ marginTop: 14 }}>{action}</div>}
    </div>
  );
}

export function Loading({ label }: { label?: string }) {
  return (
    <div className="loading">
      <div className="spinner" />
      {label && <span>{label}</span>}
    </div>
  );
}

export function Skeleton({ w = '100%', h = 14, r }: { w?: number | string; h?: number; r?: number }) {
  return <div className="skeleton" style={{ width: w, height: h, borderRadius: r }} />;
}

// ---- Segmented tabs with a sliding indicator ------------------------------------------------

export function Tabs<K extends string>({
  items,
  value,
  onChange,
  id,
}: {
  items: { key: K; label: ReactNode; count?: number | null; tone?: string }[];
  value: K;
  onChange: (k: K) => void;
  id: string;
}) {
  return (
    <div className="tabs" role="tablist">
      {items.map((t) => (
        <button key={t.key} role="tab" aria-selected={value === t.key} className={`tab ${value === t.key ? 'on' : ''}`} onClick={() => onChange(t.key)}>
          {value === t.key && <motion.span layoutId={`tab-${id}`} className="tab-ind" transition={{ type: 'spring', stiffness: 520, damping: 40 }} />}
          <span className="tab-label">{t.label}</span>
          {t.count !== undefined && t.count !== null && t.count > 0 && <span className={`tab-count ${t.tone ?? ''}`}>{compact(t.count)}</span>}
        </button>
      ))}
    </div>
  );
}

// ---- Level indicator -----------------------------------------------------------------------

export function LevelMark({ level, crash }: { level: string; crash?: boolean }) {
  return <span className={`level-mark lvl lvl-${level} ${crash ? 'is-crash' : ''}`} aria-label={level} />;
}

// ---- Crash-free meter ----------------------------------------------------------------------

export function healthTone(v: number | null | undefined): 'none' | 'bad' | 'warn' | 'good' {
  if (v === null || v === undefined) return 'none';
  if (v < 98) return 'bad';
  if (v < 99.5) return 'warn';
  return 'good';
}

/** A crash-free meter that magnifies the part that matters: 90% reads empty, 100% full. */
export function Meter({ value, width = 120 }: { value: number | null | undefined; width?: number }) {
  const pct = value === null || value === undefined ? 0 : Math.max(2, Math.min(100, (value - 90) * 10));
  return (
    <span className={`meter t-${healthTone(value)}`} style={{ width }}>
      <motion.span className="meter-fill" initial={{ width: 0 }} animate={{ width: `${pct}%` }} transition={{ duration: 0.8, ease: [0.22, 1, 0.36, 1] }} />
    </span>
  );
}
