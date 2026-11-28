import { createContext, useContext, useSyncExternalStore } from 'react';
import type { Project } from './api';

export interface ProjectCtx {
  project: Project;
  org: string;
  slug: string;
  /** App path prefix: `/<org>/<project>`. */
  base: string;
  /** API path prefix: `/projects/<org>/<project>`. */
  api: string;
}

export const ProjectContext = createContext<ProjectCtx | null>(null);

export function makeProjectCtx(project: Project): ProjectCtx {
  const org = project.organization.slug;
  return { project, org, slug: project.slug, base: `/${org}/${project.slug}`, api: `/projects/${org}/${project.slug}` };
}

export function useProject(): ProjectCtx {
  const p = useContext(ProjectContext);
  if (!p) throw new Error('useProject outside a project view');
  return p;
}

// ---- Live signal: views report "new data arrived", the logo answers with a ping ---------------

let pings = 0;
const listeners = new Set<() => void>();
export function signalLive() {
  pings++;
  listeners.forEach((l) => l());
}
export function useLivePings(): number {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => pings,
  );
}
