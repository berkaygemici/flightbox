// The commits most likely behind an event: those in the issue's release (and the four before)
// that changed the files its in-app frames point at, as Sentry's suspect commits.

import { useQuery } from '@tanstack/react-query';
import { GitCommitHorizontal } from 'lucide-react';
import { motion } from 'motion/react';
import { api } from '../lib/api';
import { ago } from '../lib/format';
import { useNow } from '../lib/hooks';
import { useProject } from '../lib/project';
import { initials } from './Collab';
import { Tip } from './ui';

interface Committer {
  author: { name: string | null; email: string | null; id: string | null };
  commits: { id: string; message: string | null; dateCreated: string | null; repository: { name: string } | null; score: number; files: string[] }[];
}

export function SuspectCommits({ eventId }: { eventId: string }) {
  const { api: p } = useProject();
  const now = useNow();
  const q = useQuery({ queryKey: ['committers', p, eventId], queryFn: () => api.get<{ committers: Committer[] }>(`${p}/events/${eventId}/committers/`), staleTime: 60_000 });
  const list = q.data?.committers ?? [];
  if (!list.length) return null;
  return (
    <motion.section className="suspects" initial={{ opacity: 0, y: -4 }} animate={{ opacity: 1, y: 0 }}>
      <span className="eyebrow">
        <GitCommitHorizontal size={12} /> Suspect commit{list.length > 1 || list[0].commits.length > 1 ? 's' : ''}
      </span>
      {list.slice(0, 3).flatMap((c) =>
        c.commits.slice(0, 2).map((cm) => (
          <div key={cm.id} className="suspect">
            <Tip label={c.author.email ?? ''}>
              <span className={`assignee sm ${c.author.id ? '' : 'ext'}`}>{initials(c.author.name ?? c.author.email ?? '?')}</span>
            </Tip>
            <span className="suspect-msg">{cm.message?.split('\n')[0] ?? cm.id}</span>
            <span className="faint small suspect-meta">
              <span className="mono">{cm.id.slice(0, 7)}</span> · {c.author.name ?? c.author.email}
              {cm.dateCreated && <> · {ago(cm.dateCreated, now)}</>}
              {cm.files[0] && (
                <>
                  {' '}
                  · changed <span className="mono">{cm.files[0]}</span>
                </>
              )}
            </span>
          </div>
        )),
      )}
    </motion.section>
  );
}
