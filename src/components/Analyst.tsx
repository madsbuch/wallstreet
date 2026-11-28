import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import Markdown, { type Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import { Link as PathLink, useLocation, useNavigate } from "react-router";
import { api, errorMessage, type ChatItem, type ChatSummary, type SendContext, type Status } from "../api";
import { Link } from "../router";
import { Icon, ICONS } from "./Icon";

/** The agent's profession, the name its messages show under (counsel.profession). */
const PROFESSION = "Analyst";

// The chat last open, to come back to it when the panel opens again. Dev builds keep their own.
// Spec: DEV-2
const CHAT_KEY = import.meta.env.DEV ? "wallstreet.dev.analyst-chat" : "wallstreet.analyst-chat";
function lastChat(): string | null {
  try {
    return localStorage.getItem(CHAT_KEY);
  } catch {
    return null;
  }
}
function rememberChat(id: string | null) {
  try {
    if (id) localStorage.setItem(CHAT_KEY, id);
    else localStorage.removeItem(CHAT_KEY);
  } catch {
    /* storage unavailable: the panel opens on the list */
  }
}

/** The analyst's chat: beside the open place on a computer, over it on a narrow screen. */
// Spec: UI-9, ANL-1, counsel.CHT-2
export function AnalystPanel({
  status,
  onClose,
  onChanged,
}: {
  status: Status;
  onClose: () => void;
  onChanged: () => Promise<void>;
}) {
  // null: the list of chats; "new": a chat not started yet; otherwise a chat's id.
  // The panel opens on the chat last open, or on the list.
  const [open, setOpenState] = useState<string | null>(lastChat);
  const setOpen = (next: string | null) => {
    setOpenState(next);
    rememberChat(next === "new" ? null : next);
  };

  return (
    <aside className="analyst" aria-label={PROFESSION}>
      <div className="analyst-head">
        <button
          className={open === null ? "icon-btn active" : "icon-btn"}
          onClick={() => setOpen(null)}
          aria-pressed={open === null}
        >
          <Icon d={ICONS.holdings} />
          <span>Chats</span>
        </button>
        <strong className="analyst-title">{PROFESSION}</strong>
        <button className="btn small ghost" onClick={() => setOpen("new")}>
          New chat
        </button>
        <button className="icon-btn" onClick={onClose} aria-label="Close the analyst" title="Close">
          <Icon d={ICONS.close} />
        </button>
      </div>
      {open === null ? (
        <ChatList onOpen={setOpen} />
      ) : (
        <ChatView
          key={open}
          chatId={open === "new" ? null : open}
          status={status}
          onStarted={setOpen}
          onDeleted={() => setOpen(null)}
          onMissing={() => setOpen(null)}
          onNew={() => setOpen("new")}
          onChanged={onChanged}
        />
      )}
    </aside>
  );
}

const when = (unix: number) => {
  const d = new Date(unix * 1000);
  const today = new Date();
  return d.toDateString() === today.toDateString()
    ? d.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" })
    : d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: d.getFullYear() === today.getFullYear() ? undefined : "numeric" });
};

/** The chats, last used first. */
function ChatList({ onOpen }: { onOpen: (id: string) => void }) {
  const [chats, setChats] = useState<ChatSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    api.chats().then(setChats, (e) => setError(errorMessage(e)));
  }, []);
  if (error) return <div className="analyst-body callout error small">{error}</div>;
  if (!chats) return <div className="analyst-body muted small">Loading…</div>;
  return (
    <div className="analyst-body chat-list">
      {chats.length === 0 && <div className="muted small">No chats yet.</div>}
      {chats.map((c) => (
        <button key={c.id} className="chat-link" onClick={() => onOpen(c.id)}>
          <span className="chat-link-title">{c.title ?? "Untitled chat"}</span>
          <span className="small muted">{when(c.updatedAt)}</span>
        </button>
      ))}
    </div>
  );
}

/** What the user has open, for the analyst to know what "this" is. */
// Spec: counsel.DAT-8, counsel.IDN-2
function useSendContext(): () => SendContext {
  const location = useLocation();
  return useCallback(() => {
    const holding = /^\/holdings\/([^/]+)$/.exec(location.pathname);
    return {
      path: location.pathname,
      item: holding?.[1] ? decodeURIComponent(holding[1]) : null,
      timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
      now: new Date().toLocaleString("en-GB", { dateStyle: "full", timeStyle: "short" }),
    };
  }, [location.pathname]);
}

type Live = { items: ChatItem[]; text: string };

// Spec: counsel.AGT-1, counsel.AGT-2, counsel.CHT-3, counsel.CHT-4, counsel.SET-5
function ChatView({
  chatId,
  status,
  onStarted,
  onDeleted,
  onNew,
  onChanged,
  onMissing,
}: {
  chatId: string | null;
  status: Status;
  onStarted: (id: string) => void;
  onDeleted: () => void;
  /** The chat to open no longer exists. */
  onMissing: () => void;
  onNew: () => void;
  onChanged: () => Promise<void>;
}) {
  const [id, setId] = useState(chatId);
  const [title, setTitle] = useState<string | null>(null);
  const [items, setItems] = useState<ChatItem[]>([]);
  const [live, setLive] = useState<Live | null>(null);
  const [draft, setDraft] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [renaming, setRenaming] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const context = useSendContext();
  const navigate = useNavigate();
  const end = useRef<HTMLDivElement>(null);

  const reload = useCallback(async (chat: string) => {
    try {
      const c = await api.chat(chat);
      setTitle(c.title);
      setItems(c.items);
    } catch (e) {
      setError(errorMessage(e));
    }
  }, []);

  useEffect(() => {
    if (!chatId) return;
    api.chat(chatId).then(
      (c) => {
        setTitle(c.title);
        setItems(c.items);
      },
      () => onMissing(),
    );
    // Only when the chat to show changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [chatId]);
  useEffect(() => end.current?.scrollIntoView({ block: "end" }), [items, live]);

  const analyst = status.analyst;
  const blocked = analyst.missing != null || analyst.modelMissing;
  const busy = live != null;

  const send = async () => {
    const text = draft.trim();
    if (!text || busy || blocked) return;
    setDraft("");
    setError(null);
    setItems((all) => [...all, { kind: "user", text }]);
    setLive({ items: [], text: "" });
    let current = id;
    try {
      current = await api.send(id, text, context(), (e) => {
        switch (e.kind) {
          case "chat":
            current = e.id;
            setId(e.id);
            break;
          case "text":
            setLive((l) => l && { ...l, text: l.text + e.delta });
            break;
          case "item":
            // A finished answer replaces the text streamed for it; anything
            // else (a query, a change) follows the text written before it.
            setLive((l) => l && { items: [...l.items, e.item], text: e.item.kind === "assistant" ? "" : l.text });
            // Spec: counsel.ACT-9
            if (e.item.kind === "open") void navigate(e.item.path);
            break;
          case "changed":
            void onChanged();
            break;
          case "title":
            setTitle(e.title);
            break;
          case "done":
            break;
        }
      });
    } catch (e) {
      setError(errorMessage(e));
    }
    setLive(null);
    if (current) {
      await reload(current);
      if (current !== chatId) onStarted(current);
    }
  };

  const stop = () => {
    if (id) void api.stop(id);
  };

  const onKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      void send();
    }
  };

  const shown = live ? [...items, ...live.items] : items;

  return (
    <>
      {id && (
        <div className="chat-bar">
          {renaming ? (
            <input
              className="chat-rename"
              defaultValue={title ?? ""}
              autoFocus
              aria-label="Chat title"
              onBlur={(e) => {
                const t = e.currentTarget.value.trim();
                setRenaming(false);
                if (t && t !== title) api.renameChat(id, t).then(() => setTitle(t), (err) => setError(errorMessage(err)));
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") e.currentTarget.blur();
                if (e.key === "Escape") setRenaming(false);
              }}
            />
          ) : (
            <button className="chat-title" onClick={() => setRenaming(true)} title="Rename">
              {title ?? "Untitled chat"}
            </button>
          )}
          <button className="btn small ghost" onClick={() => setDeleting(true)} disabled={busy}>
            Delete
          </button>
        </div>
      )}
      {deleting && id && (
        <div className="callout warn small" role="alertdialog" aria-label="Delete the chat">
          <span>Delete this chat and all its messages? Changes it made stay.</span>
          <div className="row">
            <button
              className="btn small danger"
              onClick={() => api.deleteChat(id).then(onDeleted, (e) => setError(errorMessage(e)))}
            >
              Delete
            </button>
            <button className="btn small ghost" onClick={() => setDeleting(false)} autoFocus>
              Keep it
            </button>
          </div>
        </div>
      )}

      <div className="analyst-body chat">
        {shown.length === 0 && !blocked && (
          <div className="muted small chat-hello">
            Ask about your accounts: why a year's lager is what it is, which holdings lack a price, what a transaction
            was. The {PROFESSION.toLowerCase()} can also set prices, classifications and the like when you ask.
          </div>
        )}
        {shown.map((item, i) => (
          <Item
            key={i}
            item={item}
            onChanged={async () => {
              if (id) await reload(id);
              await onChanged();
            }}
            onNew={onNew}
          />
        ))}
        {live?.text && <AssistantText text={live.text} />}
        {busy && !live.text && <div className="muted small typing">Working…</div>}
        {error && <div className="callout error small">{error}</div>}
        <div ref={end} />
      </div>

      {/* Spec: counsel.AGT-1, counsel.SET-5 */}
      {analyst.missing === "key" ? (
        <div className="callout small chat-setup">
          <span>Add an OpenRouter API key for the {PROFESSION.toLowerCase()} first.</span>
          <Link className="btn small" to="/settings/analyst">
            Open Settings
          </Link>
        </div>
      ) : analyst.missing === "model" ? (
        <div className="callout small chat-setup">
          <span>Choose the model the {PROFESSION.toLowerCase()} runs on first.</span>
          <Link className="btn small" to="/settings/analyst">
            Open Settings
          </Link>
        </div>
      ) : analyst.modelMissing ? (
        <div className="callout warn small chat-setup">
          <span>
            OpenRouter no longer offers <span className="mono">{analyst.model}</span>. Choose another model.
          </span>
          <Link className="btn small" to="/settings/analyst">
            Open Settings
          </Link>
        </div>
      ) : null}

      <div className="chat-input">
        <textarea
          rows={2}
          placeholder={`Ask the ${PROFESSION.toLowerCase()}…`}
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={onKey}
          disabled={blocked}
          aria-label={`Message to the ${PROFESSION.toLowerCase()}`}
        />
        {busy ? (
          <button className="btn small" onClick={stop}>
            Stop
          </button>
        ) : (
          <button className="btn small" onClick={() => void send()} disabled={blocked || !draft.trim()}>
            Send
          </button>
        )}
      </div>
    </>
  );
}

/** How the analyst's Markdown is shown: addresses in the app open in it; nothing else
 * navigates the window or loads anything from the network. Raw HTML is never rendered. */
const MARKDOWN: Components = {
  a: ({ href, children }) =>
    href?.startsWith("/") ? (
      <PathLink to={href}>{children}</PathLink>
    ) : (
      <span className="md-link" title={href}>
        {children}
        {href && typeof children === "string" && children !== href ? <span className="muted"> ({href})</span> : null}
      </span>
    ),
  img: ({ alt }) => <span className="muted">[{alt || "image"}]</span>,
  table: ({ children }) => (
    <div className="table-wrap">
      <table className="md-table">{children}</table>
    </div>
  ),
};

// Spec: counsel.CHT-8
function AssistantText({ text, model, stopped }: { text: string; model?: string; stopped?: boolean }) {
  return (
    <div className="msg assistant">
      <div className="msg-from small">
        {PROFESSION}
        {model ? <span className="muted"> · {model}</span> : null}
      </div>
      <div className="msg-text md">
        <Markdown remarkPlugins={[remarkGfm]} components={MARKDOWN}>
          {text}
        </Markdown>
      </div>
      {stopped && <div className="small muted">Stopped.</div>}
    </div>
  );
}

const cell = (v: unknown) => (v == null ? "" : typeof v === "string" ? v : JSON.stringify(v));

// Spec: counsel.ACT-5, counsel.ACT-6, counsel.ACT-7, counsel.DAT-9, counsel.AGT-4, counsel.CHT-6
function Item({ item, onChanged, onNew }: { item: ChatItem; onChanged: () => Promise<void>; onNew: () => void }) {
  const [note, setNote] = useState<string | null>(null);
  const [working, setWorking] = useState(false);
  const act = async (p: Promise<string | null>) => {
    setWorking(true);
    try {
      setNote(await p);
      await onChanged();
    } catch (e) {
      setNote(errorMessage(e));
    }
    setWorking(false);
  };

  switch (item.kind) {
    case "user":
      return (
        <div className="msg user">
          <div className="msg-text">{item.text}</div>
        </div>
      );
    case "assistant":
      return <AssistantText text={item.text} model={item.model} stopped={item.stopped} />;
    case "query":
      return (
        <details className="tool query">
          <summary>
            {item.error ? "Query refused" : `Looked up ${item.rowCount} row${item.rowCount === 1 ? "" : "s"}`}
            {item.truncated && " (cut short)"}
          </summary>
          <pre className="mono small">{item.sql}</pre>
          {item.error ? (
            <div className="small neg">{item.error}</div>
          ) : (
            item.rows.length > 0 && (
              <div className="table-wrap">
                <table className="query-rows small">
                  <thead>
                    <tr>
                      {item.columns.map((c) => (
                        <th key={c}>{c}</th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {item.rows.map((r, i) => (
                      <tr key={i}>
                        {r.map((v, j) => (
                          <td key={j} className="mono">
                            {cell(v)}
                          </td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )
          )}
        </details>
      );
    case "change":
      return (
        <div className="tool change">
          <span>
            {item.state === "undone" ? "Undone: " : "Changed: "}
            {item.summary}
          </span>
          <span className="row">
            {item.path && (
              <PathLink className="btn small ghost" to={item.path}>
                Open
              </PathLink>
            )}
            {item.state === "done" && (
              <button
                className="btn small ghost"
                disabled={working}
                onClick={() => void act(api.undo(item.id).then((r) => (r.undone ? null : r.reason ?? "Couldn't undo.")))}
              >
                Undo
              </button>
            )}
          </span>
          {note && <div className="small incomplete">{note}</div>}
        </div>
      );
    case "proposal":
      return (
        <div className="tool proposal">
          <div>
            <strong>
              {item.state === "proposed" ? "Proposed: " : item.state === "confirmed" ? "Done: " : "Declined: "}
            </strong>
            {item.summary}
          </div>
          {item.state === "proposed" && <div className="small">This would lose: {item.lost}</div>}
          {item.state === "proposed" && (
            <span className="row">
              <button className="btn small danger" disabled={working} onClick={() => void act(api.confirm(item.id, true).then(() => null))}>
                Confirm
              </button>
              <button className="btn small ghost" disabled={working} onClick={() => void act(api.confirm(item.id, false).then(() => null))}>
                Decline
              </button>
            </span>
          )}
          {note && <div className="small neg">{note}</div>}
        </div>
      );
    case "open":
      return (
        <div className="tool small muted">
          Opened <PathLink to={item.path}>{item.path}</PathLink>
        </div>
      );
    case "error":
      return (
        <div className="callout error small">
          <span>{item.message}</span>
          {item.errorKind === "tooLong" && (
            <button className="btn small" onClick={onNew}>
              Start a new chat
            </button>
          )}
          {(item.errorKind === "key" || item.errorKind === "model" || item.errorKind === "credit") && (
            <Link className="btn small" to="/settings/analyst">
              Open Settings
            </Link>
          )}
        </div>
      );
  }
}
