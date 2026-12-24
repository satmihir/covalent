import { useEffect, useLayoutEffect, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { api, ApiError, describe, type Consent, type SessionRow, type SessionView } from "./api";
import { ArrowUpIcon } from "./icons";
import { activityText, answerError, apply, remaining, resolvedText, type Answer } from "./sessionView";
import { ActionRow, Reply } from "./Thread";

type Connection = "connecting" | "open" | "reconnecting" | "missing";

/** Session is the live view of one coding session Covalent started here with re:agent: what it
 *  says and does, a way to send it a message, and its workspace requests to answer. It shows
 *  what the session reports and never assumes an outcome. */
export function Session({ id }: { id: string }) {
  const [view, setView] = useState<SessionView | null>(null);
  const [connection, setConnection] = useState<Connection>("connecting");
  const [answer, setAnswer] = useState<Answer | null>(null);

  useEffect(() => {
    let closed = false;
    let source: EventSource | null = null;
    let retry: ReturnType<typeof setTimeout> | undefined;
    const connect = () => {
      source = new EventSource(api.sessionEventsUrl(id));
      source.onmessage = (message) => {
        setConnection("open");
        setView((current) => apply(current, JSON.parse(message.data)));
      };
      source.onerror = () => {
        if (closed) return;
        if (source?.readyState !== EventSource.CLOSED) {
          // The browser reconnects by itself; the server starts again from a snapshot.
          setConnection("reconnecting");
          return;
        }
        // The stream was refused: ask why, without holding a stream open.
        const abort = new AbortController();
        fetch(api.sessionEventsUrl(id), { signal: abort.signal })
          .then((response) => {
            abort.abort();
            if (closed) return;
            if (response.status === 401) location.assign("/login");
            else if (response.status === 404) setConnection("missing");
            else {
              setConnection("reconnecting");
              retry = setTimeout(connect, 3000);
            }
          })
          .catch(() => {
            if (closed) return;
            setConnection("reconnecting");
            retry = setTimeout(connect, 3000);
          });
      };
    };
    connect();
    return () => {
      closed = true;
      source?.close();
      clearTimeout(retry);
    };
  }, [id]);

  useEffect(() => {
    document.title = view ? `${view.name} · live session · Covalent` : "Live session · Covalent";
  }, [view?.name]);

  if (connection === "missing") {
    return (
      <div className="session-page">
        <div className="session-empty" role="alert">
          <h1>No live view for this session</h1>
          <p>Only coding sessions Covalent started on this computer with re:agent can be watched here.</p>
        </div>
      </div>
    );
  }
  if (!view) {
    return (
      <div className="session-page">
        <p className="session-empty" role="status">
          {connection === "reconnecting" ? "Can't reach Covalent. Trying again…" : "Connecting to the session…"}
        </p>
      </div>
    );
  }
  return (
    <div className="session-page">
      <Header view={view} />
      {connection === "reconnecting" && (
        <p className="session-banner" role="status">Lost the connection. Reconnecting…</p>
      )}
      {!view.live && (
        <p className="session-banner" role="status">
          The session is not running. Its history is below; sending a message starts it again.
        </p>
      )}
      {view.live && !view.approvals.available && (
        <p className="session-banner" role="status">
          This view can't answer workspace requests. {view.approvals.reason}
        </p>
      )}
      <Transcript id={id} view={view} answer={answer} onAnswer={setAnswer} />
      <Composer id={id} view={view} />
    </div>
  );
}

function Header({ view }: { view: SessionView }) {
  const label = !view.live
    ? "Not running"
    : view.consent
      ? "Needs your answer"
      : view.run
        ? activityText(view.run.activity)
        : "Idle";
  return (
    <header className="session-head">
      <div className="session-title">
        <h1>{view.name}</h1>
        <p>
          {view.repo} · {view.model}
          {view.effort ? ` ${view.effort}` : ""}
        </p>
      </div>
      <span className={`session-state ${view.live && view.run ? "working" : ""}`}>{label}</span>
    </header>
  );
}

type TranscriptProps = { id: string; view: SessionView; answer: Answer | null; onAnswer: (a: Answer) => void };

function Transcript({ id, view, answer, onAnswer }: TranscriptProps) {
  const scroller = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);
  useLayoutEffect(() => {
    const element = scroller.current;
    if (element && pinned.current) element.scrollTop = element.scrollHeight;
  }, [view.rows, view.preview, view.consent, view.resolved]);
  const onScroll = () => {
    const element = scroller.current;
    if (element) pinned.current = element.scrollHeight - element.scrollTop - element.clientHeight < 80;
  };
  return (
    <main className="thread" ref={scroller} onScroll={onScroll}>
      <div className="thread-inner">
        {groups(view.rows).map((group) =>
          Array.isArray(group) ? (
            <div className="activity" key={group[0].key}>
              <ul className="actions">
                {group.map((row) => row.action && <ActionRow key={row.key} action={row.action} />)}
              </ul>
            </div>
          ) : (
            <Line key={group.key} row={group} />
          ),
        )}
        {view.live && view.run && (
          <div className="row session-live" aria-live="polite">
            <p className="session-activity">
              <span className="action-spinner" aria-hidden /> {activityText(view.run.activity)}
            </p>
            {view.preview && <Reply text={view.preview} />}
          </div>
        )}
        {view.consent && (
          <ConsentPrompt
            key={view.consent.approval_id}
            id={id}
            consent={view.consent}
            available={view.approvals.available}
            onAnswer={onAnswer}
          />
        )}
        {view.resolved && !view.consent && (
          <p className="row session-notice" role="status">
            {resolvedText(view.resolved.state, view.resolved.approval_id, answer)}
          </p>
        )}
      </div>
    </main>
  );
}

/** Groups puts consecutive tool rows together, as a reply's activity is shown. */
function groups(rows: SessionRow[]): (SessionRow | SessionRow[])[] {
  const out: (SessionRow | SessionRow[])[] = [];
  for (const row of rows) {
    const last = out[out.length - 1];
    if (row.role === "tool" && Array.isArray(last)) last.push(row);
    else out.push(row.role === "tool" ? [row] : row);
  }
  return out;
}

function Line({ row }: { row: SessionRow }) {
  if (row.role === "user") {
    return (
      <div className="row user">
        <div className="bubble">{row.text}</div>
      </div>
    );
  }
  if (row.role === "summary") return <p className="row session-notice">{row.text}</p>;
  return (
    <div className="row">
      <Reply text={row.text} />
    </div>
  );
}

type ConsentProps = { id: string; consent: Consent; available: boolean; onAnswer: (a: Answer) => void };

function ConsentPrompt({ id, consent, available, onAnswer }: ConsentProps) {
  const [sent, setSent] = useState<"allow" | "deny" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);

  const decide = (decision: "allow" | "deny") => {
    setSent(decision);
    setError(null);
    onAnswer({ approvalId: consent.approval_id, decision });
    // Success only means re:agent took the answer; the outcome arrives as an event.
    api.sessionDecide(id, crypto.randomUUID(), consent.approval, decision).catch((e: unknown) => {
      setError(e instanceof ApiError ? answerError(e.code, e.message) : describe(e));
      setSent(null);
    });
  };

  const restrictions = [
    consent.read_only && "The session stays read-only there.",
    consent.plan && "The session is planning, so it will not change files there yet.",
  ].filter(Boolean);
  return (
    <section className="consent" aria-labelledby={`consent-${consent.approval_id}`}>
      <h2 id={`consent-${consent.approval_id}`}>The agent asks to work in another folder</h2>
      <p className="consent-path">{consent.path}</p>
      <p>
        {consent.missing
          ? "This folder does not exist yet. Allowing lets the agent create it and work there; it does not create it."
          : "This folder exists. Allowing lets the agent work there until this session's process exits."}
      </p>
      {restrictions.map((text) => (
        <p key={String(text)}>{text}</p>
      ))}
      {available ? (
        <div className="consent-actions">
          <button type="button" className="consent-deny" disabled={sent !== null} onClick={() => decide("deny")}>
            Deny
          </button>
          <button type="button" className="consent-allow" disabled={sent !== null} onClick={() => decide("allow")}>
            Allow
          </button>
          <span className="consent-deadline">{remaining(consent.deadline_at_ms, now)}</span>
        </div>
      ) : (
        <p>This view can't answer it; it is refused if nobody does before it times out.</p>
      )}
      {sent && !error && (
        <p role="status" className="consent-waiting">
          Sent {sent === "allow" ? "Allow" : "Deny"}. Waiting for the session to confirm…
        </p>
      )}
      {error && <p role="alert" className="consent-error">{error}</p>}
    </section>
  );
}

function Composer({ id, view }: { id: string; view: SessionView }) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const send = (event?: FormEvent) => {
    event?.preventDefault();
    const message = text.trim();
    if (!message || sending) return;
    setText("");
    setSending(true);
    setError(null);
    setNote(null);
    api.sessionSend(id, crypto.randomUUID(), message).then(
      ({ queued }) => {
        setNote(queued ? "Queued: it starts when the current turn ends." : null);
      },
      (e: unknown) => {
        // Words typed while it was sending stay, after the message that did not go.
        setText((newer) => (newer.trim() ? `${message}\n\n${newer}` : message));
        setError(describe(e));
      },
    ).finally(() => setSending(false));
  };
  const onKeyDown = (event: KeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) send();
    if (event.key === "Enter" && !event.shiftKey) event.preventDefault();
  };
  return (
    <div className="composer-dock">
      {error && <p className="notice" role="alert"><span>{error}</span></p>}
      <form className="composer" onSubmit={send}>
        <textarea
          rows={1}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={onKeyDown}
          placeholder={view.live ? "Message the session" : "Message the session to start it again"}
          aria-label="Message the session"
        />
        <button className="send-button" type="submit" disabled={!text.trim() || sending} aria-label="Send">
          <ArrowUpIcon />
        </button>
      </form>
      <p className="session-footnote" role="status">
        {note ?? "Turns started here don't send a notice to the chat."}
      </p>
    </div>
  );
}
