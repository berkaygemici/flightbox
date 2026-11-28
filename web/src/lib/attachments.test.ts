import { describe, expect, it } from 'vitest';
import { attachmentKind } from '../components/AttachmentViewer';

// What Sentry Unity 4.8 attached in the crashlab player run (types as sentry-dotnet names them).
describe('attachmentKind', () => {
  it('recognises what the Unity SDK sends', () => {
    expect(attachmentKind({ id: '1', name: 'view-hierarchy.json', type: 'event.view_hierarchy', size: 471, mimetype: 'application/json' })).toBe('hierarchy');
    expect(attachmentKind({ id: '2', name: 'screenshot.jpg', type: 'event.attachment', size: 15231, mimetype: 'image/jpeg' })).toBe('image');
    expect(attachmentKind({ id: '3', name: 'Player.log', type: 'event.attachment', size: 9000, mimetype: 'text/plain' })).toBe('text');
    expect(attachmentKind({ id: '4', name: 'minidump.dmp', type: 'event.minidump', size: 60e6, mimetype: null })).toBe('binary');
    expect(attachmentKind({ id: '5', name: 'Player-prev.log', type: 'event.attachment', size: 10, mimetype: null })).toBe('text');
  });
});
