// Thin client for flightbox's /api/0. The session cookie authenticates; requests are same-origin.

export class ApiError extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

export interface Page<T> {
  items: T[];
  next: string | null;
}

async function request<T>(method: string, path: string, body?: unknown): Promise<{ data: T; headers: Headers }> {
  const res = await fetch(`/api/0${path}`, {
    method,
    credentials: 'same-origin',
    headers: body === undefined ? {} : { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (res.status === 401 && !path.startsWith('/auth/')) {
    onUnauthorized?.();
  }
  if (!res.ok) {
    let detail = res.statusText;
    try {
      detail = (await res.json()).detail ?? detail;
    } catch {
      /* not JSON */
    }
    throw new ApiError(res.status, detail);
  }
  // 204 has no body; 202 may (unmerge answers with the new issue) or may not.
  const text = res.status === 204 ? '' : await res.text();
  const data = (text ? JSON.parse(text) : null) as T;
  return { data, headers: res.headers };
}

export let onUnauthorized: (() => void) | null = null;
export function setUnauthorizedHandler(f: () => void) {
  onUnauthorized = f;
}

export const api = {
  get: <T>(p: string) => request<T>('GET', p).then((r) => r.data),
  post: <T>(p: string, b?: unknown) => request<T>('POST', p, b ?? {}).then((r) => r.data),
  put: <T>(p: string, b: unknown) => request<T>('PUT', p, b).then((r) => r.data),
  del: (p: string) => request<null>('DELETE', p).then(() => undefined),
  /** GET with Sentry's Link-header cursor pagination. */
  async page<T>(p: string): Promise<Page<T>> {
    const { data, headers } = await request<T[]>('GET', p);
    const link = headers.get('link') ?? '';
    const m = /rel="next"; results="true"; cursor="([^"]+)"/.exec(link);
    return { items: data, next: m ? m[1] : null };
  },
};

// ---- Shapes (the subset of the API the UI reads) ----

export interface User { id: string; email: string; name: string; isAdmin: boolean }
export interface Project { id: string; slug: string; name: string; platform: string | null; organization: { slug: string } }
export interface Issue {
  id: string; shortId: string; title: string; culprit: string | null; level: string; status: string; substatus: string | null;
  statusDetails: Record<string, unknown>; isCrash: boolean; firstSeen: string; lastSeen: string; count: string; userCount: number;
  firstRelease: { version: string } | null; lastRelease: { version: string } | null; metadata: Record<string, string>;
  stats: Record<string, [number, number][]>; platform: string | null;
  activity?: Activity[]; tags?: TagSummary[]; userReportCount?: number; latestEventId?: string | null;
  grouping?: { variant: string; components: string[]; rule?: string | null };
  assignedTo?: { type: string; id: string; name: string; email: string } | null; priority?: string; numComments?: number;
  annotations?: { id: string; url: string; displayName: string }[];
}
export interface Activity { id: string; type: string; data: Record<string, unknown>; dateCreated: string; user?: { id: string; name: string | null; email: string | null } | null }
export interface TagSummary { key: string; totalValues: number; uniqueValues: number; topValues: { value: string; count: number }[] }
export interface Frame {
  function?: string; module?: string; filename?: string; abs_path?: string; lineno?: number; colno?: number; in_app?: boolean;
  package?: string; instruction_addr?: string; pre_context?: string[]; context_line?: string; post_context?: string[];
  data?: { category?: string; symbolicator_status?: string }; trust?: string; raw_function?: string;
}
export interface Stacktrace { frames: Frame[] }
export interface ExceptionValue { type?: string; value?: string; module?: string; mechanism?: { type?: string; handled?: boolean }; stacktrace?: Stacktrace; thread_id?: number }
export interface Thread { id: number; name?: string; crashed?: boolean; current?: boolean; stacktrace?: Stacktrace }
export interface Breadcrumb { timestamp?: string | number; type?: string; category?: string; level?: string; message?: string; data?: Record<string, unknown> }
export interface EventEntry { type: string; data: any }
export interface Event {
  eventID: string; groupID: string | null; title: string; culprit: string | null; message: string; platform: string; level: string;
  dateCreated: string; dateReceived: string; release: { version: string } | null; environment: string | null; user: Record<string, unknown> | null;
  contexts: Record<string, Record<string, unknown>>; sdk: { name?: string; version?: string } | null; tags: { key: string; value: string }[];
  errors: { type: string; message?: string }[]; entries: EventEntry[]; previousEventID?: string | null; nextEventID?: string | null;
  attachments: { id: string; name: string; type: string; size: number; mimetype: string | null }[];
  extra?: Record<string, unknown>;
}
export interface Health {
  sessions: number; crashed: number; abnormal: number; unhandled: number; errored: number; users: number; crashed_users: number;
  crash_free_sessions: number | null; crash_free_users: number | null;
  adoption?: number | null; sessionsAdoption?: number | null; totalUsers24h?: number; totalSessions24h?: number;
}
export interface Release {
  version: string; shortVersion: string; dateCreated: string; dateReleased: string | null; newGroups: number; commitCount: number;
  lastEvent: string | null; firstEvent: string | null; lastDeploy: { environment: string; dateFinished: string } | null;
  projects: { slug: string; newGroups: number; healthData?: Health; hasHealthData?: boolean }[];
}
export interface Overview {
  events: [number, number][]; crashes: [number, number][]; newIssues: number; regressions: number; usersAffected: number;
  unresolvedIssues: number; releases: { version: string; health: Health }[];
}
export interface Feedback {
  id: string; eventID: string | null; name: string | null; email: string | null; comments: string; dateCreated: string;
  issue?: { id: string; shortId: string; title: string } | null;
}
/** A row of `/projects/{org}/{project}/events/` and `/issues/{id}/events/`. */
export interface EventSummary {
  eventID: string; dateCreated: string; title: string; level: string; release: string | null; environment: string | null;
  groupID?: string | null; shortId?: string | null; user?: Record<string, unknown> | null; tags?: { key: string; value: string }[];
}
/** One row of `/projects/{org}/{project}/stats/`: hourly ingest outcomes. */
export interface Outcome { timestamp: string; category: string; outcome: string; reason: string; quantity: number }
export interface ClientKey {
  id: string; name: string; isActive: boolean; dateCreated: string; dsn: { public: string; minidump: string };
  rateLimit: { count: number; window: number } | null;
}
export interface AlertCondition { type: string; count?: number; window_minutes?: number; threshold?: number; min_sessions?: number; percent?: number }
export interface AlertMatch { key?: string; attribute?: string; match: string; value?: string }
export interface AlertFilters {
  environment?: string[]; level?: string[]; priority?: string[]; age?: { older_than_minutes?: number; newer_than_minutes?: number };
  min_events?: number; assigned?: string; latest_release?: boolean; tags?: AlertMatch[]; attributes?: AlertMatch[];
}
export interface AlertRule {
  id: string; name: string; conditions: AlertCondition[]; filters: AlertFilters | null;
  actions: { type: string; webhook_url?: string }[]; frequency_minutes: number; lastFired: string | null; dateCreated?: string;
}
export interface DebugFile {
  id: string; objectName: string; debugId: string; symbolType: string; cpuName: string | null; size?: number; dateCreated: string;
  data: { features: string[] };
}
export interface Member { id: string; email: string; name: string; isAdmin: boolean; dateJoined: string; hasPassword?: boolean }
export interface ApiToken { id: string; name: string | null; scopes: string[]; dateCreated: string; lastUsed?: string | null; tokenLastCharacters?: string }
export interface ProjectDetail extends Project { eventRetentionDays: number; minidumpRetentionDays: number }
export interface Commit { id: string; message: string | null; author?: { name?: string; email?: string } | null; dateCreated?: string | null }
export interface Deploy { id: string; environment: string; name: string | null; dateStarted: string | null; dateFinished: string }
