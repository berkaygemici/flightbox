// How a stack trace is laid out: most recent call first, in-app frames shown, runs of system
// frames folded into one row. Kept free of React so it can be tested on its own.

import type { Frame } from './api';
import { basename } from './format';

export type FrameRef = { frame: Frame; index: number };
export type Block = { kind: 'frame'; frame: Frame; index: number } | { kind: 'run'; frames: FrameRef[]; id: number };

/** Frames arrive caller first (Sentry's order); they are shown crashing frame first. */
export function orderFrames(frames: Frame[]): Frame[] {
  return [...frames].reverse();
}

/**
 * Groups frames for display. Without any in-app frame (a crash inside the engine) every frame
 * matters, so nothing folds. Otherwise runs of two or more system frames fold into one block; the
 * crashing frame (index 0) always shows on its own.
 */
export function layoutFrames(ordered: Frame[], expandAll = false): Block[] {
  const hasInApp = ordered.some((f) => f.in_app);
  if (!hasInApp || expandAll) return ordered.map((frame, index) => ({ kind: 'frame', frame, index }));
  const out: Block[] = [];
  let run: FrameRef[] = [];
  const flush = () => {
    if (run.length === 1) out.push({ kind: 'frame', ...run[0] });
    else if (run.length > 1) out.push({ kind: 'run', frames: run, id: run[0].index });
    run = [];
  };
  ordered.forEach((frame, index) => {
    if (frame.in_app || index === 0) {
      flush();
      out.push({ kind: 'frame', frame, index });
    } else run.push({ frame, index });
  });
  flush();
  return out;
}

/** The frame that starts open: the innermost in-app frame with source, as Sentry does. */
export function initiallyOpen(ordered: Frame[]): number {
  return ordered.findIndex((f) => f.in_app && !!f.context_line);
}

/** A frame no symbol resolved: no function and no file, only an address. */
export const unsymbolicated = (f: Frame) => !f.function && !f.filename;

/** Where a frame lives: the managed module, or the native image's file name. */
export function frameOrigin(f: Frame): string {
  if (f.module && !f.package?.includes('/') && !f.package?.includes('\\')) return f.module;
  return basename(f.package) || f.module || '';
}

/** The distinct images or modules of a folded run, for its summary line. */
export function runOrigins(frames: FrameRef[]): string[] {
  return [...new Set(frames.map((x) => basename(x.frame.package) || x.frame.module || '').filter(Boolean))];
}

/** Whether a frame has anything to show when expanded. */
export const hasDetail = (f: Frame) => !!(f.context_line || f.instruction_addr || f.package || f.abs_path);
