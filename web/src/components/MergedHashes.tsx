// The grouping hashes an issue is made of, and unmerge: Sentry's "Merged issues" tab
// (GET/PUT .../issues/{id}/hashes/). Picked hashes move, with their events, into one new issue.

import { useQuery, useQueryClient } from '@tanstack/react-query';
import { Split } from 'lucide-react';
import { motion } from 'motion/react';
import { useState } from 'react';
import { api } from '../lib/api';
import { ago, compact } from '../lib/format';
import { useNow } from '../lib/hooks';
import { useProject } from '../lib/project';
import { navigate } from '../lib/router';
import { toast } from './Toasts';
import { Check, Loading } from './ui';

export interface IssueHash {
  id: string;
  count: number;
  latestEvent: { eventID: string; title: string; culprit: string | null; dateCreated: string };
}

export function useIssueHashes(issueId: string) {
  const { org } = useProject();
  return useQuery({ queryKey: ['issue-hashes', org, issueId], queryFn: () => api.get<IssueHash[]>(`/organizations/${org}/issues/${issueId}/hashes/`) });
}

export function MergedHashes({ issueId }: { issueId: string }) {
  const { org, base } = useProject();
  const qc = useQueryClient();
  const now = useNow();
  const q = useIssueHashes(issueId);
  const [picked, setPicked] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const hashes = q.data ?? [];
  const toggle = (id: string) =>
    setPicked((p) => {
      const n = new Set(p);
      if (n.has(id)) n.delete(id);
      else n.add(id);
      return n;
    });

  async function unmerge() {
    setBusy(true);
    try {
      const qs = [...picked].map((h) => `id=${encodeURIComponent(h)}`).join('&');
      const out = await api.put<{ id: string; shortId: string; events: number }>(`/organizations/${org}/issues/${issueId}/hashes/?${qs}`, {});
      toast(`Moved ${out.events} event${out.events === 1 ? '' : 's'} to ${out.shortId}`, {
        action: { label: 'Open', run: () => navigate(`${base}/issues/${out.id}`) },
      });
      setPicked(new Set());
      void qc.invalidateQueries({ queryKey: ['issue-hashes', org, issueId] });
      void qc.invalidateQueries({ queryKey: ['issue'] });
      void qc.invalidateQueries({ queryKey: ['issues'] });
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    } finally {
      setBusy(false);
    }
  }

  if (q.isLoading) return <Loading />;
  return (
    <section className="card merged">
      <div className="merged-head">
        <p className="faint">
          Events group by a fingerprint of their stack. This issue holds {hashes.length} of them. Pick the ones that do not belong and split them into a new issue.
        </p>
        <button className="btn primary" disabled={busy || picked.size === 0 || picked.size === hashes.length} onClick={() => void unmerge()}>
          <Split size={14} /> Unmerge {picked.size > 0 ? picked.size : ''}
        </button>
      </div>
      <ul className="merged-list">
        {hashes.map((h, i) => (
          <motion.li key={h.id} initial={{ opacity: 0, y: 4 }} animate={{ opacity: 1, y: 0 }} transition={{ delay: i * 0.03 }} className={picked.has(h.id) ? 'on' : ''}>
            <Check checked={picked.has(h.id)} onChange={() => toggle(h.id)} label={`Pick ${h.latestEvent.title}`} />
            <span className="merged-t" onClick={() => toggle(h.id)}>
              <b>{h.latestEvent.title}</b>
              <span className="mono faint small">
                {h.latestEvent.culprit ? `${h.latestEvent.culprit} · ` : ''}
                {h.id.slice(0, 12)}
              </span>
            </span>
            <span className="merged-n">
              <b className="num">{compact(h.count)}</b>
              <span className="faint small">events · last {ago(h.latestEvent.dateCreated, now)}</span>
            </span>
          </motion.li>
        ))}
      </ul>
      {picked.size > 0 && picked.size === hashes.length && <p className="faint small merged-warn">Leave at least one fingerprint in this issue.</p>}
    </section>
  );
}
