import { api, ApiError, type Project, type User } from './api';

class Session {
  user = $state<User | null>(null);
  scopes = $state<string[]>([]);
  projects = $state<Project[]>([]);
  ready = $state(false);

  isAdmin = $derived(this.user?.isAdmin ?? false);

  async load(): Promise<boolean> {
    try {
      const me = await api.get<{ user: User; scopes: string[] }>('/users/me/');
      this.user = me.user;
      this.scopes = me.scopes;
      const orgs = await api.get<{ slug: string }[]>('/organizations/');
      const all: Project[] = [];
      for (const o of orgs) all.push(...(await api.get<Project[]>(`/organizations/${o.slug}/projects/`)));
      this.projects = all;
      return true;
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) {
        this.user = null;
        return false;
      }
      throw e;
    } finally {
      this.ready = true;
    }
  }

  async login(email: string, password: string) {
    await api.post('/auth/login/', { email, password });
    await this.load();
  }

  async logout() {
    try {
      await api.post('/auth/logout/');
    } finally {
      this.user = null;
      this.projects = [];
    }
  }
}

export const session = new Session();
