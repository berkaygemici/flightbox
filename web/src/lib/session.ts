// Who is signed in and which projects they can see. Loaded once, kept in React Query's cache.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { api, ApiError, type Project, type User } from './api';

export interface Session {
  user: User;
  scopes: string[];
  projects: Project[];
}

async function loadSession(): Promise<Session | null> {
  try {
    const me = await api.get<{ user: User; scopes: string[] }>('/users/me/');
    const orgs = await api.get<{ slug: string }[]>('/organizations/');
    const projects = (await Promise.all(orgs.map((o) => api.get<Project[]>(`/organizations/${o.slug}/projects/`)))).flat();
    return { user: me.user, scopes: me.scopes, projects };
  } catch (e) {
    if (e instanceof ApiError && e.status === 401) return null;
    throw e;
  }
}

export function useSession() {
  return useQuery({ queryKey: ['session'], queryFn: loadSession, staleTime: 5 * 60_000, retry: 1 });
}

/** The session, for views that only render once it is known. */
export function useMe(): Session {
  const { data } = useSession();
  if (!data) throw new Error('useMe outside a signed-in view');
  return data;
}

export function useSessionActions() {
  const qc = useQueryClient();
  return {
    async login(email: string, password: string) {
      await api.post('/auth/login/', { email, password });
      await qc.invalidateQueries({ queryKey: ['session'] });
    },
    async logout() {
      try {
        await api.post('/auth/logout/');
      } finally {
        qc.clear();
        qc.setQueryData(['session'], null);
      }
    },
  };
}
