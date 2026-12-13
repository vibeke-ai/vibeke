import { useEffect, useRef, useState } from 'react';
import { LockKeyhole, MessagesSquare, RefreshCw, Reply, Send, X } from 'lucide-react';
import type { AgentInbox, AgentPost } from '@vibeke/core';
import { useConnOf, useHost } from '../../../app/hooks';
import { Button, Empty, IconButton, Notice, Spinner } from '../../../components/ui';
import { t } from '../../../i18n';
import { errorMessage } from '../../../lib/answer';
import { harnessLabel } from '../../../lib/harness';
import { isMethodNotFound } from '../../../lib/supports';
import type { WorkspaceRoute } from '../../../router';

const labels = t.agentInbox;
const clock = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
const author = (p: AgentPost) => p.author === 'user' ? labels.user : `${harnessLabel(p.harness)} · ${p.author}`;

export function AgentInboxTab({ route }: { route: WorkspaceRoute }) {
  const host = useHost(route.host);
  const connOf = useConnOf();
  const online = host?.status === 'online';
  const [data, setData] = useState<AgentInbox>();
  const [error, setError] = useState('');
  const [reply, setReply] = useState<AgentPost | null>(null);
  const [revision, setRevision] = useState(0);
  const refresh = () => setRevision((v) => v + 1);

  // Only an open, visible panel refreshes. A device read never advances an agent's cursor.
  useEffect(() => {
    if (!online) return;
    let disposed = false;
    let timer: ReturnType<typeof setTimeout>;
    const load = async () => {
      try {
        if (!document.hidden) {
          const conn = connOf(route.host);
          if (!conn) throw new Error(labels.offline);
          const result = await conn.request('inbox.peek', { workspace: route.workspace });
          if (disposed) return;
          setData(result);
          setError('');
        }
      } catch (e) {
        if (disposed) return;
        setError(isMethodNotFound(e) ? labels.update : errorMessage(e));
        if (isMethodNotFound(e)) return;
      }
      timer = setTimeout(load, 8000);
    };
    void load();
    return () => { disposed = true; clearTimeout(timer); };
  }, [connOf, online, route.host, route.workspace, revision]);

  if (!online) return <Empty title={labels.offline} />;
  const full = (host.info?.scope ?? host.record.scope) === 'full';
  return (
    <section aria-label={labels.title} className="flex min-h-0 flex-1 flex-col">
      <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-1">
        <h2 className="truncate text-sm font-medium">{data?.channel ? labels.channel(data.channel) : labels.local}</h2>
        <IconButton label={labels.refresh} onClick={refresh}><RefreshCw /></IconButton>
      </div>
      {error && <Notice>{error}</Notice>}
      {!data ? (!error && <Spinner />) : (
        <>
          <div className="min-h-0 flex-1 space-y-4 overflow-y-auto p-3 text-sm [overflow-wrap:anywhere]">
            {data.reservations.length > 0 && (
              <section className="space-y-2">
                <h3 className="flex items-center gap-1.5 font-medium"><LockKeyhole className="size-4" />{labels.deployments}</h3>
                {data.reservations.map((r) => (
                  <div key={r.id} className="rounded-lg border border-border bg-surface p-2.5">
                    <strong>{r.service} · {r.environment}</strong>
                    <div className="text-xs text-muted">{r.owner} · {r.workspace} · <code title={r.commit}>{r.commit.slice(0, 10)}</code></div>
                    <div className="text-xs text-muted">{labels.until(clock(r.expires_at_ms))}</div>
                  </div>
                ))}
              </section>
            )}
            <section className="space-y-2">
              <h3 className="font-medium">{labels.agents} · {data.agents.length}</h3>
              {!data.agents.length && <p className="text-muted">{labels.noAgents}</p>}
              {data.agents.map((a) => (
                <div key={a.run} className="border-l-2 border-border pl-2">
                  <div className="flex items-baseline justify-between gap-2">
                    <strong>{a.name ? `@${a.name} · ` : ''}{harnessLabel(a.harness)}</strong>
                    <span className="shrink-0 text-xs text-muted">{a.state.replaceAll('_', ' ')}</span>
                  </div>
                  <div className="text-xs text-muted">{[a.run, a.workspace, a.branch].filter(Boolean).join(' · ')}</div>
                  {a.status && <p>{a.status}</p>}
                </div>
              ))}
            </section>
            <section className="space-y-2">
              <h3 className="font-medium">{labels.posts} · {data.posts.length}</h3>
              {!data.posts.length && <Empty icon={<MessagesSquare />} title={labels.empty} />}
              {data.posts.slice().reverse().map((post) => {
                const parent = post.reply_to && data.posts.find((p) => p.id === post.reply_to);
                return (
                  <article key={post.id} className="rounded-lg border border-border bg-surface px-3 py-2">
                    <div className="flex items-center justify-between gap-1 text-xs text-muted">
                      <span>{author(post)} · {post.workspace}</span>
                      <time title={new Date(post.sent_at_ms).toLocaleString()}>{clock(post.sent_at_ms)}</time>
                    </div>
                    {post.reply_to && <blockquote className="my-1 line-clamp-2 border-l-2 border-border pl-2 text-xs text-muted">{parent ? parent.body : labels.expired}</blockquote>}
                    <p className="mt-1 whitespace-pre-wrap">{post.body}</p>
                    {full && <button type="button" className="vk-focus mt-1 flex items-center gap-1 py-1 text-xs text-muted hover:text-fg" onClick={() => setReply(post)}><Reply className="size-3" />{labels.reply}</button>}
                  </article>
                );
              })}
            </section>
          </div>
          {full && <Composer key={data.room} room={data.room} route={route} reply={data.posts.find((p) => p.id === reply?.id) ?? null} clear={() => setReply(null)} refresh={refresh} />}
        </>
      )}
    </section>
  );
}

function Composer({ room, route, reply, clear, refresh }: {
  room: string; route: WorkspaceRoute; reply: AgentPost | null; clear(): void; refresh(): void;
}) {
  const connOf = useConnOf();
  const input = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    if (reply) input.current?.focus();
  }, [reply?.id]);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const body = text.trim();
  const tooLong = new TextEncoder().encode(body).length > 2048;
  const send = async () => {
    const conn = connOf(route.host);
    if (!conn || !body || busy || tooLong) return;
    // Disabling the submit button can otherwise leave focus on the document
    // and prevent the phone dialog from receiving Escape.
    input.current?.focus();
    setBusy(true);
    setError('');
    try {
      await conn.request('inbox.publish', { workspace: route.workspace, room, body, ...(reply ? { reply_to: reply.id } : {}) });
      setText('');
      clear();
      refresh();
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <form className="shrink-0 border-t border-border p-2 pb-[max(0.5rem,env(safe-area-inset-bottom))]" onSubmit={(e) => { e.preventDefault(); void send(); }}>
      {reply && <div className="flex items-center justify-between gap-2 text-xs text-muted"><span className="truncate">{author(reply)} · {reply.body}</span><IconButton label={labels.cancel} onClick={clear}><X /></IconButton></div>}
      {(error || tooLong) && <Notice>{tooLong ? labels.tooLong : error}</Notice>}
      <div className="flex items-end gap-2">
        <textarea ref={input} aria-label={labels.placeholder} placeholder={labels.placeholder} className="vk-focus min-w-0 flex-1 resize-none rounded-lg border border-border bg-surface p-2 text-base sm:text-sm" rows={2} readOnly={busy} value={text} onChange={(e) => setText(e.target.value)} />
        <Button type="submit" size="sm" icon={<Send />} busy={busy} disabled={!body || tooLong}>{labels.post}</Button>
      </div>
    </form>
  );
}
