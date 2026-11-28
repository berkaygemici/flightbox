import { describe, expect, it } from 'vitest';
import type { Frame } from './api';
import { initiallyOpen, layoutFrames, orderFrames, runOrigins } from './frames';

// A Mono exception as Unity sends it, caller first: engine → game code → BCL.
const managed: Frame[] = [
  { function: 'InvokeMethod', module: 'UnityEngine.SetupCoroutine', package: 'UnityEngine.CoreModule', in_app: false },
  { function: 'MoveNext', module: 'UnityEngine.Coroutine', package: 'UnityEngine.CoreModule', in_app: false },
  { function: 'Update', module: 'CrashLab.Door', filename: 'Door.cs', lineno: 42, context_line: 'owner.Open();', in_app: true },
  { function: 'Open', module: 'CrashLab.Inventory', filename: 'Inventory.cs', lineno: 17, in_app: true },
  { function: 'ThrowHelper', module: 'System.ThrowHelper', package: 'mscorlib', in_app: false },
  { function: 'Throw', module: 'System.Runtime.ExceptionServices', package: 'mscorlib', in_app: false },
];

describe('layoutFrames', () => {
  it('shows the crashing frame first and folds runs of system frames', () => {
    const ordered = orderFrames(managed);
    expect(ordered[0].function).toBe('Throw');
    const blocks = layoutFrames(ordered);
    expect(blocks.map((b) => (b.kind === 'frame' ? b.frame.function : `run:${b.frames.length}`))).toEqual([
      'Throw', // the crashing frame always stands alone
      'ThrowHelper', // a run of one is not folded
      'Open',
      'Update',
      'run:2',
    ]);
  });

  it('keeps every frame of a native crash without in-app frames', () => {
    const native: Frame[] = [
      { function: 'BaseThreadInitThunk', package: 'C:\\Windows\\System32\\kernel32.dll' },
      { function: 'PlayerMain', package: 'C:\\Game\\UnityPlayer.dll' },
      { instruction_addr: '0x7ffb12340000', package: 'C:\\Game\\UnityPlayer.dll' },
    ];
    const blocks = layoutFrames(orderFrames(native));
    expect(blocks).toHaveLength(3);
    expect(blocks.every((b) => b.kind === 'frame')).toBe(true);
  });

  it('expands everything on request', () => {
    expect(layoutFrames(orderFrames(managed), true)).toHaveLength(managed.length);
  });

  it('opens the innermost in-app frame that has source', () => {
    const ordered = orderFrames(managed);
    expect(ordered[initiallyOpen(ordered)].function).toBe('Update');
    expect(initiallyOpen(orderFrames([{ function: 'x', in_app: false }]))).toBe(-1);
  });

  it('names the images of a folded run once each', () => {
    const blocks = layoutFrames(orderFrames(managed));
    const run = blocks.find((b) => b.kind === 'run');
    expect(run && run.kind === 'run' && runOrigins(run.frames)).toEqual(['UnityEngine.CoreModule']);
  });
});
