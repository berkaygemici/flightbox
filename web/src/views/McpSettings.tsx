import { Check as CheckIcon, Copy, KeyRound } from 'lucide-react';
import { AnimatePresence, motion } from 'motion/react';
import { useState } from 'react';
import { api } from '../lib/api';
import { useCopy } from '../lib/hooks';
import { toast } from '../components/Toasts';
import { Tabs } from '../components/ui';

const TOOLS: [string, string][] = [
  ['list_issues', 'Search issues with Sentry’s query syntax (is:crash, release:…, os.name:…)'],
  ['get_issue', 'An issue with its latest stack trace: file and line, source, breadcrumbs, device'],
  ['get_event', 'One specific event of an issue'],
  ['list_issue_events', 'Recent events of an issue, by release, OS and device'],
  ['get_project_overview', 'Events, crashes, regressions and crash-free rate for a period'],
  ['get_release_health', 'Crash-free sessions and players per release, new issues in a release'],
  ['update_issue', 'Resolve, ignore or reopen an issue'],
  ['list_projects', 'The projects the token can see'],
];

type Client = 'claude-code' | 'cursor' | 'vscode' | 'stdio';

function snippet(client: Client, url: string, token: string): { where: string; code: string } {
  const endpoint = `${url}/mcp`;
  switch (client) {
    case 'claude-code':
      return { where: 'Run in a terminal', code: `claude mcp add --transport http flightbox ${endpoint} \\\n  --header "Authorization: Bearer ${token}"` };
    case 'cursor':
      return {
        where: '~/.cursor/mcp.json (or .cursor/mcp.json in a project)',
        code: JSON.stringify({ mcpServers: { flightbox: { url: endpoint, headers: { Authorization: `Bearer ${token}` } } } }, null, 2),
      };
    case 'vscode':
      return {
        where: '.vscode/mcp.json',
        code: JSON.stringify({ servers: { flightbox: { type: 'http', url: endpoint, headers: { Authorization: `Bearer ${token}` } } } }, null, 2),
      };
    case 'stdio':
      return {
        where: 'Claude Desktop’s claude_desktop_config.json, or any client that runs a local command. Needs the flightbox binary on that machine.',
        code: JSON.stringify({ mcpServers: { flightbox: { command: 'flightbox', args: ['mcp', '--url', url], env: { FLIGHTBOX_TOKEN: token } } } }, null, 2),
      };
  }
}

export function Mcp() {
  const [token, setToken] = useState<string | null>(null);
  const [client, setClient] = useState<Client>('claude-code');
  const [copied, copy] = useCopy();
  const url = location.origin;
  const shown = token ?? '<your token>';
  const s = snippet(client, url, shown);

  async function create() {
    try {
      const t = await api.post<{ token: string }>('/api-tokens/', { name: 'AI assistant (MCP)' });
      setToken(t.token);
      toast('Token created. It is shown only here, once.');
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), { tone: 'error' });
    }
  }

  return (
    <>
      <div className="set-intro">
        <h2>AI assistants</h2>
        <p>
          flightbox speaks the Model Context Protocol, so Claude Code, Cursor, VS Code and other MCP clients can read your crashes: ask “why does the game crash on
          Windows since 1.2?” and the assistant gets the stack trace with file and line, the breadcrumbs and the devices, right next to your code.
        </p>
      </div>

      <div className="card set-card">
        <div className="set-card-h">
          <span className="step">1</span>
          <strong>A token for the assistant</strong>
        </div>
        <p className="faint small" style={{ marginTop: -6 }}>
          It acts with your permissions. Revoke it any time under API tokens.
        </p>
        <AnimatePresence mode="wait" initial={false}>
          {token ? (
            <motion.div key="t" className="copyrow" initial={{ opacity: 0, y: 4 }} animate={{ opacity: 1, y: 0 }}>
              <input className="input mono" readOnly value={token} onFocus={(e) => e.target.select()} />
              <button className="btn" onClick={() => copy(token)}>
                {copied === token ? <CheckIcon size={14} /> : <Copy size={14} />} {copied === token ? 'Copied' : 'Copy'}
              </button>
            </motion.div>
          ) : (
            <motion.div key="b" initial={{ opacity: 0 }} animate={{ opacity: 1 }}>
              <button className="btn primary" onClick={() => void create()}>
                <KeyRound size={14} /> Create a token
              </button>
            </motion.div>
          )}
        </AnimatePresence>
      </div>

      <div className="card set-card">
        <div className="set-card-h">
          <span className="step">2</span>
          <strong>Connect your assistant</strong>
        </div>
        <div>
          <Tabs
            id="mcp-client"
            value={client}
            onChange={setClient}
            items={[
              { key: 'claude-code', label: 'Claude Code' },
              { key: 'cursor', label: 'Cursor' },
              { key: 'vscode', label: 'VS Code' },
              { key: 'stdio', label: 'Claude Desktop / stdio' },
            ]}
          />
        </div>
        <span className="field-hint">{s.where}</span>
        <div className="code-wrap">
          <pre className="code">{s.code}</pre>
          <button className="btn sm code-copy" onClick={() => copy(s.code)}>
            {copied === s.code ? <CheckIcon size={13} /> : <Copy size={13} />} {copied === s.code ? 'Copied' : 'Copy'}
          </button>
        </div>
        <span className="field-hint">
          Endpoint: <code>{url}/mcp</code> (Streamable HTTP, protocol 2024-11-05 to 2026-07-28).
        </span>
      </div>

      <div className="card set-card">
        <div className="set-card-h">
          <strong>What the assistant can do</strong>
        </div>
        <div className="tools">
          {TOOLS.map(([name, what]) => (
            <div key={name} className="tool">
              <code>{name}</code>
              <span className="faint">{what}</span>
            </div>
          ))}
        </div>
      </div>
    </>
  );
}
