// Issue state changes as the API takes them (Sentry's issue PUT body), with the words the UI uses.

import { api } from './api';

export type Change = { body: Record<string, unknown>; done: string };

export const RESOLVE: Change = { body: { status: 'resolved' }, done: 'Resolved' };
export const RESOLVE_NEXT: Change = { body: { status: 'resolvedInNextRelease' }, done: 'Resolved in the next release' };
export const RESOLVE_CURRENT: Change = { body: { status: 'resolved', statusDetails: { inRelease: 'latest' } }, done: 'Resolved in the current release' };
export const REOPEN: Change = { body: { status: 'unresolved' }, done: 'Reopened' };
export const IGNORE_ESCALATING: Change = { body: { status: 'ignored', substatus: 'archived_until_escalating' }, done: 'Ignored until it escalates' };

export const IGNORE_OPTIONS: { group: string; items: { label: string; change: Change; hint?: string }[] }[] = [
  { group: '', items: [{ label: 'Until it escalates', change: IGNORE_ESCALATING, hint: 'i' }] },
  {
    group: 'For a while',
    items: [
      { label: '1 hour', change: { body: { status: 'ignored', statusDetails: { ignoreDuration: 60 } }, done: 'Ignored for an hour' } },
      { label: '24 hours', change: { body: { status: 'ignored', statusDetails: { ignoreDuration: 1440 } }, done: 'Ignored for 24 hours' } },
      { label: '1 week', change: { body: { status: 'ignored', statusDetails: { ignoreDuration: 10080 } }, done: 'Ignored for a week' } },
    ],
  },
  {
    group: 'Until it happens again',
    items: [
      { label: '100 more events', change: { body: { status: 'ignored', statusDetails: { ignoreCount: 100 } }, done: 'Ignored until 100 more events' } },
      { label: '10 more players', change: { body: { status: 'ignored', statusDetails: { ignoreUserCount: 10 } }, done: 'Ignored until 10 more players' } },
    ],
  },
  { group: '', items: [{ label: 'Forever', change: { body: { status: 'ignored', substatus: 'archived_forever' }, done: 'Ignored forever' } }] },
];

/** Bulk update through the project's issue list endpoint (`PUT ...issues/?id=1&id=2`). */
export function bulkUpdate(apiBase: string, ids: string[], body: Record<string, unknown>) {
  const qs = ids.map((i) => `id=${encodeURIComponent(i)}`).join('&');
  return api.put<Record<string, unknown>>(`${apiBase}/issues/?${qs}`, body);
}

/** Whether an issue in this status still belongs on a list tab after a change. */
export function stillMatches(tab: string, status: string): boolean {
  switch (tab) {
    case 'unresolved':
    case 'mine':
    case 'crashes':
    case 'new':
    case 'regressed':
      return status === 'unresolved';
    case 'ignored':
      return status === 'ignored';
    case 'resolved':
      return status === 'resolved';
    default:
      return true;
  }
}

/** What a status change does to an issue's status field. */
export function statusAfter(body: Record<string, unknown>): string {
  const s = String(body.status ?? '');
  return s === 'resolvedInNextRelease' ? 'resolved' : s;
}
