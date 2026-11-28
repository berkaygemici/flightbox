import { useQuery } from '@tanstack/react-query';
import { MessageSquareQuote } from 'lucide-react';
import { motion } from 'motion/react';
import { useMemo, useState } from 'react';
import { api, type Feedback as FeedbackItem } from '../lib/api';
import { ago, dateTime } from '../lib/format';
import { useNow } from '../lib/hooks';
import { useProject } from '../lib/project';
import { Link } from '../lib/router';
import { Empty, Loading } from '../components/ui';

export function Feedback() {
  const { api: apiBase, base } = useProject();
  const now = useNow();
  const [filter, setFilter] = useState('');
  const q = useQuery({ queryKey: ['feedback', apiBase], queryFn: () => api.get<FeedbackItem[]>(`${apiBase}/user-feedback/`), refetchInterval: 60_000 });
  const items = useMemo(() => {
    const f = filter.trim().toLowerCase();
    const all = q.data ?? [];
    return f ? all.filter((x) => `${x.comments} ${x.name ?? ''} ${x.email ?? ''} ${x.issue?.title ?? ''}`.toLowerCase().includes(f)) : all;
  }, [q.data, filter]);

  return (
    <div className="page narrow">
      <header className="page-head">
        <div>
          <h1 className="page-title">Player feedback</h1>
          <p className="page-sub">Reports players sent from the game, each linked to the error it came with.</p>
        </div>
        <div className="page-actions">
          <input className="input" placeholder="Filter feedback" value={filter} onChange={(e) => setFilter(e.target.value)} style={{ width: 220 }} />
        </div>
      </header>
      {q.isLoading ? (
        <Loading />
      ) : !q.data?.length ? (
        <Empty title="No feedback yet" icon={<MessageSquareQuote size={18} />}>
          The Sentry SDK’s user feedback (<code>SentrySdk.CaptureFeedback</code>) arrives here.
        </Empty>
      ) : (
        <div className="fb-feed">
          {items.map((f, i) => (
            <motion.article key={f.id} className="fb card" initial={{ opacity: 0, y: 6 }} animate={{ opacity: 1, y: 0 }} transition={{ delay: Math.min(0.3, i * 0.03) }}>
              <p>“{f.comments}”</p>
              <footer>
                <span className="avatar sm">{(f.name ?? 'A').slice(0, 1).toUpperCase()}</span>
                <span className="fb-who">{f.name ?? 'Anonymous'}</span>
                {f.email && <span className="faint">{f.email}</span>}
                <span className="faint" title={dateTime(f.dateCreated)}>
                  · {ago(f.dateCreated, now)}
                </span>
                {f.issue && (
                  <Link className="fb-issue" href={`${base}/issues/${f.issue.id}${f.eventID ? `?event=${f.eventID}` : ''}`}>
                    <span className="mono">{f.issue.shortId}</span>
                    <span className="fb-issue-t">{f.issue.title}</span>
                  </Link>
                )}
              </footer>
            </motion.article>
          ))}
          {items.length === 0 && <Empty title="Nothing matches this filter" />}
        </div>
      )}
    </div>
  );
}
