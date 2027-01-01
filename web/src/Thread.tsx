import { Fragment, memo, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import { api, describe, type Action, type Attachment, type Image, type Job, type Message, type Pointer, type Preview, type Source } from "./api";
import { kind, size } from "./fileView";
import {
  CheckIcon,
  ChevronIcon,
  CloseIcon,
  CopyIcon,
  DownloadIcon,
  ForkIcon,
  GlobeIcon,
  ImageIcon,
  SpeakerIcon,
  StopIcon,
  TerminalIcon,
} from "./icons";
import { placeJobs } from "./job";
import { JobCard } from "./JobCard";
import { nativeApp } from "./nativeApp";
import { liveSessions } from "./sessionView";
import { ConfirmationPanel } from "./ConfirmationPanel";
import { McpDecisionStatus, McpReviewCard } from "./McpReviewCard";
import type { McpConsentView, McpDecision, McpReview } from "./mcpConsent";
import { widgetAnswerPresentation, messageConfirmation, pendingConfirmation, isConfirmationAnswer, type ConfirmationAttempt, type ConfirmationValue } from "./confirmation";

type Props = {
  chatId: string | null;
  messages: Message[];
  /** jobs are the chat's job cards, each shown under the reply that started it. */
  jobs: Job[];
  /** pointers say which replies passed something on to a job whose card is in another chat. */
  pointers?: Pointer[];
  previews: Record<string, Preview>;
  /** fileUrl is where one of the chat's files, or an older chat's picture, is served. */
  fileUrl: (path: string) => string;
  /** onOpenFile shows one of the chat's files in the files panel; older chats have none. */
  onOpenFile?: (path: string) => void;
  /** onRetry is absent when the chat cannot take messages, as when it is archived. */
  onRetry?: (message: Message) => void;
  onFork?: (message: Message) => void;
  /** onSpeak reads a finished reply aloud, or stops it; it is absent without voice. */
  onSpeak?: (message: Message) => void;
  /** speaking is the ID of the reply being read aloud. */
  speaking: string | null;
  onCodingReplyViewed: (noticeId: string) => void;
  confirmationDisabled?: string;
  confirmationAttempts?: Record<string, ConfirmationAttempt>;
  widgetDrafts: Map<string, Record<string, string | string[]>>;
  onConfirmation?: (message: Message, value: ConfirmationValue) => void;
  onCheckConfirmation?: (message: Message) => void;
  mcpConsent: McpConsentView;
  onMcpDecision: (review: McpReview, decision: McpDecision) => void;
  onMcpRetry: (attempt: NonNullable<McpConsentView["attempt"]>) => void;
  memory: Pinned;
};

/** Pinned says which facts are still in memory, null until that is known, and takes one back. */
type Pinned = { ids: Set<string> | null; onUndo: (id: string) => void };

export const Reply = memo(function Reply({ text }: { text: string }) {
  return (
    <div className="markdown">
      <Markdown
        remarkPlugins={[remarkGfm]}
        components={{
          a: ({ node: _node, ...props }) => <a {...props} target="_blank" rel="noreferrer" />,
        }}
      >
        {text}
      </Markdown>
    </div>
  );
});

// The server retains noncanonical closing words before the question fallback.
// Show those words as well as the interactive question, without duplicating the fallback.
function questionLead(message: Message): string {
  const widget = messageConfirmation(message);
  if (!widget) return "";
  const fallback = widget.type === "widget" ? widget.prompt : `${widget.prompt}\n\nReply Yes or No.`;
  if (message.text === fallback) return "";
  const suffix = `\n\n${fallback}`;
  return message.text.endsWith(suffix) ? message.text.slice(0, -suffix.length) : message.text;
}

export type ReplyRef = Pick<Message, "id" | "chat_id">;

export function CodingReply({ notice, onViewed, onClose }: { notice: ReplyRef; onViewed: (id: string) => void; onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    dialog.current?.showModal();
    let closed = false;
    api.codingReply(notice.chat_id, notice.id).then(
      (reply) => { if (!closed) setText(reply); },
      (error) => { if (!closed) setError(describe(error)); },
    );
    return () => { closed = true; };
  }, [notice.chat_id, notice.id]);

  // Seeing the notice or opening the loading dialog isn't enough. Observe the actual reply,
  // and take a fresh observation when a background tab comes back into view.
  useEffect(() => {
    const content = body.current;
    if (!content) return;
    let viewed = false;
    const observer = new IntersectionObserver(([entry]) => {
      if (viewed || !dialog.current?.open || document.visibilityState !== "visible" || !entry?.isIntersecting) return;
      if (!entry.intersectionRect.width || !entry.intersectionRect.height) return;
      viewed = true;
      observer.disconnect();
      onViewed(notice.id);
    });
    const observe = () => {
      observer.disconnect();
      if (!viewed && document.visibilityState === "visible") observer.observe(content);
    };
    observe();
    document.addEventListener("visibilitychange", observe);
    return () => {
      observer.disconnect();
      document.removeEventListener("visibilitychange", observe);
    };
  }, [text, notice.id, onViewed]);

  return (
    <dialog ref={dialog} className="coding-reply" aria-labelledby={titleId} onClose={onClose}>
      <header>
        <h2 id={titleId}>Coding reply</h2>
        <form method="dialog">
          <button className="icon-button" aria-label="Close coding reply" title="Close"><CloseIcon /></button>
        </form>
      </header>
      {error ? <p role="alert">{error}</p> : text ? (
        <div ref={body}><Reply text={text} /></div>
      ) : <p role="status">Loading coding reply…</p>}
    </dialog>
  );
}

function SessionNotice({ message, onViewed }: { message: Message; onViewed: (id: string) => void }) {
  const [open, setOpen] = useState(false);
  return (
    <div className="row session-notice">
      {message.text}
      {message.has_coding_reply && (
        <>
          <button type="button" className="coding-reply-link" onClick={() => setOpen(true)} aria-haspopup="dialog">View coding reply</button>
          {open && <CodingReply notice={message} onViewed={onViewed} onClose={() => setOpen(false)} />}
        </>
      )}
    </div>
  );
}

/** JobEnded says that a job further up ended, once the chat has moved past its card. */
function JobEnded({ job }: { job: Job }) {
  const words = { working: "is still working", waiting: "is waiting for you", finished: "finished", failed: "failed", stopped: "stopped", lost: "was lost" };
  const show = () => document.getElementById(`job-${job.id}`)?.scrollIntoView({ block: "center" });
  return (
    <div className="row session-notice">
      {job.title}: {words[job.state]}
      <button type="button" className="coding-reply-link" onClick={show}>Show</button>
    </div>
  );
}

/** Link drops OpenAI's tracking parameter; the cited page is the same. */
function link(url: string): { href: string; host: string } {
  try {
    const parsed = new URL(url);
    parsed.searchParams.delete("utm_source");
    return { href: parsed.toString(), host: parsed.hostname.replace(/^www\./, "") };
  } catch {
    return { href: url, host: url };
  }
}

function Sources({ sources }: { sources: Source[] }) {
  return (
    <div className="sources" aria-label="Sources">
      {sources.map((source, i) => {
        const { href, host } = link(source.url);
        return (
          <a key={source.url} className="source" href={href} target="_blank" rel="noreferrer" title={source.title || href}>
            <span className="source-number">{i + 1}</span>
            {host}
          </a>
        );
      })}
    </div>
  );
}

function Searching() {
  return (
    <div className="searching" role="status">
      <GlobeIcon />
      <span>Searching the web…</span>
    </div>
  );
}

type ImageTileProps = Pick<Image, "width" | "height"> & {
  url: string;
  alt: string;
  downloadName?: string;
  caption?: ReactNode;
};

/** Reserve the picture's own proportions, so loading does not move the page. */
function ImageTile({ width, height, url, alt, downloadName = "", caption }: ImageTileProps) {
  const [failed, setFailed] = useState(false);
  return (
    <figure className="image-figure">
      {failed ? <p className="image-unavailable">Image unavailable.</p> : (
        <div
          className="image"
          style={{
            aspectRatio: `${width} / ${height}`,
            // A tall image is limited by the window's height, so its box narrows with it.
            maxWidth: `min(480px, calc(70vh * ${width / height}))`,
          }}
        >
          <a href={url} target="_blank" rel="noreferrer" aria-label="Open image at full size">
            <img src={url} width={width} height={height} alt={alt} loading="lazy" onError={() => setFailed(true)} />
          </a>
          <a className="image-download" href={url} download={downloadName} aria-label="Download image" title="Download">
            <DownloadIcon />
          </a>
        </div>
      )}
      {caption && <figcaption className="tool-image-caption">{caption}</figcaption>}
    </figure>
  );
}

function Images({ images, fileUrl }: { images: Image[]; fileUrl: (path: string) => string }) {
  return (
    <div className="images">
      {images.map(({ name, width, height }) => (
        <ImageTile key={name} url={fileUrl(name)} width={width} height={height} alt="Generated image" downloadName={name.split("/").pop()} />
      ))}
    </div>
  );
}

/** Keep images with their originating call, even when its activity rows are folded. */
function ToolImages({ chatId, actions }: { chatId: string; actions: Action[] }) {
  return actions.map((action) => (action.images?.length || action.image_unavailable) ? (
    <ToolImageGroup key={action.call_id} chatId={chatId} action={action} />
  ) : null);
}

function ToolImageGroup({ chatId, action }: { chatId: string; action: Action }) {
  const heading = useId();
  const { images, image_source: source, image_unavailable: unavailable } = action;
  const origin = source ? `${source.server} · ${source.tool}` : action.tool;
  return (
    <div className="images tool-images" role="group" aria-labelledby={heading}>
      <p className="tool-image-heading" id={heading}>Images from {origin}</p>
      {images?.map(({ id, width, height, label, captured_at_ms }, index) => {
        const name = label?.trim();
        const captured = captured_at_ms == null ? null : new Date(captured_at_ms);
        const time = captured && Number.isFinite(captured.valueOf()) ? (
          <time dateTime={captured.toISOString()}>{captured.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}</time>
        ) : null;
        const url = api.toolImageUrl(chatId, id);
        return (
          <ImageTile
            key={url} url={url} width={width} height={height} downloadName="tool-image.png"
            alt={name || `Tool image ${index + 1} from ${origin}`}
            caption={(name || time) && <>{name}{name && time && " · "}{time}</>}
          />
        );
      })}
      {unavailable && <p className="tool-image-note">{images?.length ? "Some tool images are unavailable." : "Tool images unavailable."}</p>}
    </div>
  );
}

type AttachedProps = {
  attachments: Attachment[];
  fileUrl: (path: string) => string;
  onOpenFile?: (path: string) => void;
};

/** Attached shows the files a prompt brought: pictures as thumbnails, others as names. Each
 *  opens in the files panel. */
function Attached({ attachments, fileUrl, onOpenFile }: AttachedProps) {
  return (
    <div className="attached">
      {attachments.map((a) => {
        const picture = kind(a.path, a.size) === "picture";
        const content = picture ? (
          <img src={fileUrl(a.path)} alt={a.path} />
        ) : (
          <>
            <span className="chip-name">{a.path}</span>
            <span className="chip-size">{size(a.size)}</span>
          </>
        );
        const className = `attached-item ${picture ? "picture" : "file"}`;
        return onOpenFile ? (
          <button key={a.path} className={className} onClick={() => onOpenFile(a.path)} title={a.path}>
            {content}
          </button>
        ) : (
          <a key={a.path} className={className} href={fileUrl(a.path)} target="_blank" rel="noreferrer" title={a.path}>
            {content}
          </a>
        );
      })}
    </div>
  );
}

/** VERBS names what each tool does while it works, once done, and in "couldn't …". */
const VERBS: Record<string, [string, string, string]> = {
  write_file: ["Writing", "Wrote", "write"],
  edit_file: ["Editing", "Edited", "edit"],
  delete_file: ["Deleting", "Deleted", "delete"],
  read_file: ["Reading", "Read", "read"],
  read_pdf: ["Reading", "Read", "read"],
  render_pdf_page: ["Rendering a page of", "Created", "render a page of"],
  view_image: ["Looking at", "Looked at", "look at"],
  list_files: ["Listing", "Listed", "list"],
  search_text: ["Searching for", "Searched for", "search for"],
  generate_image: ["Creating", "Created", "create"],
  repo_find: ["Looking for repositories matching", "Looked for repositories matching", "look for repositories matching"],
  repo_clone: ["Cloning", "Cloned", "clone"],
  reagent_settings: ["Checking re:agent settings", "Checked re:agent settings", "check re:agent settings"],
  session_start: ["Starting session", "Started session", "start session"],
  session_list: ["Checking sessions", "Checked sessions", "check sessions"],
  session_status: ["Checking on", "Checked on", "check on"],
  session_read: ["Reading the history of", "Read the history of", "read the history of"],
  session_send: ["Sending to", "Sent to", "send to"],
  session_ask: ["Asking", "Asked", "ask"],
  session_stop: ["Stopping", "Stopped", "stop"],
  show_confirmation: ["Asking for confirmation", "Asked for confirmation", "ask for confirmation"],
  remember: ["Saving to memory:", "Saved to memory:", "save to memory:"],
  search_memory: ["Searching earlier chats for", "Searched earlier chats for", "search earlier chats for"],
  show_widget: ["Preparing a question", "Asked a question", "prepare a question"],
  mcp_list: ["Discovering MCP tools", "Discovered MCP tools", "discover MCP tools"],
  mcp_describe: ["Reading an MCP tool description", "Read an MCP tool description", "read an MCP tool description"],
  mcp_call: ["Processing an MCP tool call", "Finished an MCP tool call", "finish the MCP tool call"],
};

/** Label says what one tool call did, in the words the thread shows. */
function label(action: Action): string {
  const [working, done, base] = VERBS[action.tool] ?? [`Using ${action.tool}`, `Used ${action.tool}`, `use ${action.tool}`];
  const listing = action.tool === "list_files" && (!action.target || action.target === ".");
  const quoted = action.tool === "search_text" || action.tool === "repo_find";
  const target = listing ? "the folder" : quoted ? `“${action.target ?? ""}”` : (action.target ?? "");
  // A call that names nothing, such as listing sessions, has no subject after its verb.
  const subject = target ? ` ${target}` : "";
  switch (action.state) {
    case "working":
      return `${working}${subject}…`;
    case "failed":
      if (action.tool === "read_file" && action.targets?.length) return "Read some files; others failed";
      return `Couldn't ${base}${subject}`;
    case "stopped":
      return `${working}${subject} (stopped)`;
    default:
      if (action.tool === "read_file" && action.operation === "partial_observation") return "Read several files";
      return `${action.tool === "write_file" && action.operation === "create" ? "Created" : done}${subject}`;
  }
}

/** Opens says whether a finished call left a file worth opening from its row. */
function opens(action: Action): boolean {
  return action.state === "done" && !!action.target && ["read_file", "read_pdf", "render_pdf_page", "view_image", "write_file", "edit_file", "generate_image"].includes(action.tool);
}

/** SessionLink opens a coding session's live view in a new tab. */
function SessionLink({ id, label }: { id: string; label: string }) {
  return (
    <a className="session-link" href={`/s/${id}`} target="_blank" rel="noreferrer" aria-label={label} title={label}>
      <TerminalIcon />
    </a>
  );
}

/** MemoryUndo takes back a fact a reply saved, or says that memory no longer has it. */
function MemoryUndo({ id, memory }: { id: string; memory: Pinned }) {
  if (!memory.ids) return null;
  if (!memory.ids.has(id)) return <span className="memory-gone">No longer in memory</span>;
  return (
    <button className="memory-undo" onClick={() => memory.onUndo(id)}>
      Undo
    </button>
  );
}

type ActionRowProps = {
  action: Action;
  onOpenFile?: (path: string) => void;
  /** sessionLabel names the row's live view link, which is shown only when it is given. */
  sessionLabel?: string;
  memory?: Pinned;
};

export function ActionRow({ action, onOpenFile, sessionLabel, memory }: ActionRowProps) {
  const text = label(action);
  const target = action.target;
  return (
    <li className={`action ${action.state}`} title={action.error ?? undefined}>
      <span className="action-mark" aria-hidden>
        {action.state === "done" ? <CheckIcon /> : action.state === "failed" ? <CloseIcon /> : <span className="action-spinner" />}
      </span>
      {onOpenFile && opens(action) && target ? (
        <button className="action-open" onClick={() => onOpenFile(target)}>
          {text}
        </button>
      ) : (
        <span>{text}</span>
      )}
      {!!action.targets?.length && (
        <span className="action-targets">
          {action.state === "failed" ? (action.tool === "read_file" ? " (read: " : " (changed before failure: ") : ": "}
          {action.targets.map((path, i) => (
            <span key={`${i}-${path}`}>
              {i > 0 && ", "}
              {onOpenFile ? <button className="action-open" onClick={() => onOpenFile(path)}>{path}</button> : path}
            </span>
          ))}
          {action.state === "failed" && ")"}
        </span>
      )}
      {action.tool === "read_file" && action.state === "failed" && action.error && <span> — {action.error}{action.operation === "partial_observation" && " (some results unavailable)"}</span>}
      {action.session && sessionLabel && <SessionLink id={action.session} label={sessionLabel} />}
      {action.memory && memory && <MemoryUndo id={action.memory} memory={memory} />}
    </li>
  );
}

type ActivityProps = { actions: Action[]; live: boolean; onOpenFile?: (path: string) => void; memory: Pinned };

/** Activity lists a reply's tool calls: all of them while it works, folded to one line after. */
function Activity({ actions, live, onOpenFile, memory }: ActivityProps) {
  const [open, setOpen] = useState(false);
  const failed = actions.filter((a) => a.state === "failed").length;
  const summary =
    actions.length === 1 ? label(actions[0]) : `${actions.length} actions${failed ? `, ${failed} failed` : ""}`;
  // The iPhone app has no tabs to open a live view in.
  const sessions = nativeApp ? [] : liveSessions(actions);
  const labels = new Map(sessions.map((s) => [s.id, s.label]));
  const saved = actions.filter((a) => a.memory);
  const rows = (shown: Action[]) => (
    <ul className="actions">
      {shown.map((action) => (
        <ActionRow
          key={action.call_id}
          action={action}
          onOpenFile={onOpenFile}
          sessionLabel={action.session ? labels.get(action.session) : undefined}
          memory={memory}
        />
      ))}
    </ul>
  );
  if (live) return <div className="activity">{rows(actions)}</div>;
  return (
    <div className="activity">
      <div className="activity-head">
        <button className={`activity-toggle ${open ? "open" : ""}`} onClick={() => setOpen(!open)} aria-expanded={open}>
          <span>{summary}</span>
          <ChevronIcon />
        </button>
        {/* Folded, the rows are hidden, so each session they reached keeps its link here. */}
        {!open && sessions.map((s) => <SessionLink key={s.id} id={s.id} label={s.label} />)}
        {!open && actions.length === 1 && saved[0]?.memory && <MemoryUndo id={saved[0].memory} memory={memory} />}
      </div>
      {open && rows(actions)}
      {/* What went into memory stays in sight, as it was saved without asking. */}
      {!open && actions.length > 1 && saved.length > 0 && rows(saved)}
    </div>
  );
}

function Generating() {
  return (
    <div className="image-tile" role="status">
      <ImageIcon />
      <span>Creating image…</span>
    </div>
  );
}

function Status({ message, onRetry }: { message: Message; onRetry?: (m: Message) => void }) {
  switch (message.status) {
    case "pending":
      return (
        <div className="thinking" aria-label="Thinking">
          <span />
          <span />
          <span />
        </div>
      );
    case "cancelled":
      return <p className="status-line">Stopped</p>;
    case "failed":
    case "interrupted":
      return (
        <div className="reply-error">
          <span>{message.reason ?? "This reply didn't finish."}</span>
          {onRetry && !message.mcp_effect_unknown && <button onClick={() => onRetry(message)}>Retry</button>}
        </div>
      );
    default:
      return null;
  }
}

/** Copy puts a message's text on the clipboard, a reply as its Markdown, and reports failure. */
function Copy({ text }: { text: string }) {
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => { if (timer.current) clearTimeout(timer.current); }, []);
  const copy = async () => {
    if (timer.current) clearTimeout(timer.current);
    setState("idle");
    let copied = false;
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(text);
        copied = true;
      }
    } catch { /* Try the browser's older copy command below. */ }
    if (!copied) {
      // Clipboard API may be unavailable on an HTTP-hosted page. The fallback runs
      // only on the owner's explicit click and leaves focus and selection as found.
      const focused = document.activeElement as HTMLElement | null;
      const selection = window.getSelection();
      const ranges = selection ? Array.from({ length: selection.rangeCount }, (_, i) => selection.getRangeAt(i).cloneRange()) : [];
      const input = document.createElement("textarea");
      input.value = text;
      input.setAttribute("aria-hidden", "true");
      input.style.position = "fixed";
      input.style.left = "-10000px";
      document.body.appendChild(input);
      try {
        input.focus();
        input.select();
        copied = document.execCommand("copy");
      } catch { /* A browser may forbid both clipboard APIs. */ }
      finally {
        input.remove();
        focused?.focus({ preventScroll: true });
        if (selection) { selection.removeAllRanges(); ranges.forEach((range) => selection.addRange(range)); }
      }
    }
    setState(copied ? "copied" : "failed");
    if (copied) timer.current = setTimeout(() => setState("idle"), 1500);
  };
  const label = state === "copied" ? "Copied" : "Copy";
  return <>
    <button className="action-button" onClick={() => void copy()} aria-label={label} title={label}>
      {state === "copied" ? <CheckIcon /> : <CopyIcon />}
    </button>
    {state === "failed" && <span className="copy-error" role="alert">Could not copy. Select the text and copy it manually.</span>}
  </>;
}

function ReadAloud({ active, onClick }: { active: boolean; onClick: () => void }) {
  const label = active ? "Stop reading" : "Read aloud";
  return (
    <button className={`action-button ${active ? "active" : ""}`} onClick={onClick} aria-label={label} title={label}>
      {active ? <StopIcon /> : <SpeakerIcon />}
    </button>
  );
}

export function Thread({ chatId, messages, jobs, pointers, previews, fileUrl, onOpenFile, onRetry, onFork, onSpeak, speaking, onCodingReplyViewed, confirmationDisabled, confirmationAttempts, widgetDrafts, onConfirmation, onCheckConfirmation, mcpConsent, onMcpDecision, onMcpRetry, memory }: Props) {
  const { review, attempt, blocked } = mcpConsent;
  const runId = (review?.approval ?? attempt?.request.approval)?.run.run_id;
  const scroller = useRef<HTMLDivElement>(null);
  const stuck = useRef(true);
  const hideAnswer = widgetAnswerPresentation(messages);
  const actions = (message: Message) => {
    const reply = message.role === "assistant";
    const text = (!reply || message.status === "complete") && message.text;
    const fork = message.status === "complete" ? onFork : undefined;
    if (!text && !fork) return null;
    return (
      <div className={reply ? "reply-actions" : "user-actions"}>
        {text && <Copy text={text} />}
        {reply && text && onSpeak && <ReadAloud active={speaking === message.id} onClick={() => onSpeak(message)} />}
        {fork && (
          <button className="action-button" aria-label="Fork from here" title="Fork from here" onClick={() => fork(message)}>
            <ForkIcon />
          </button>
        )}
      </div>
    );
  };
  const { under, loose, notices } = placeJobs(messages, jobs);
  const [openReply, setOpenReply] = useState<ReplyRef | null>(null);
  const cards = (list: Job[] | undefined) => list?.map((job) => (
    <div key={job.id} className="row">
      <JobCard job={job} onOpenReply={(job) => job.notice_id && setOpenReply({ id: job.notice_id, chat_id: job.chat_id })} />
    </div>
  ));

  useLayoutEffect(() => {
    stuck.current = true;
  }, [chatId]);

  // Follow new content only while the reader is already at the bottom.
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && stuck.current) el.scrollTop = el.scrollHeight;
  }, [messages, jobs, pointers, previews, chatId, review, blocked]);

  // The composer below grows and shrinks; keep the end in sight for a reader who is at it.
  useEffect(() => {
    const el = scroller.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => { if (stuck.current) el.scrollTop = el.scrollHeight; });
    observer.observe(el);
    return () => observer.disconnect();
  }, []);

  return (
    <div
      className="thread"
      ref={scroller}
      onScroll={(e) => {
        const el = e.currentTarget;
        stuck.current = el.scrollHeight - el.scrollTop - el.clientHeight < 80;
      }}
    >
      <div className="thread-inner">
        {messages.map((m) =>
          hideAnswer(m) || notices.get(m.id)?.hidden ? null : notices.has(m.id) ? (
            <JobEnded key={m.id} job={notices.get(m.id)!.job} />
          ) : m.role === "notice" ? (
            <SessionNotice key={m.id} message={m} onViewed={onCodingReplyViewed} />
          ) : m.role === "user" ? (
            <div key={m.id} className="row user">
              {m.attachments.length > 0 && <Attached attachments={m.attachments} fileUrl={fileUrl} onOpenFile={onOpenFile} />}
              {m.text && <div className="bubble">{m.text}</div>}
              {actions(m)}
            </div>
          ) : (
            <Fragment key={m.id}>
            <div className="row assistant">
              {m.status === "pending" &&
              previews[m.id] &&
              (previews[m.id].text || previews[m.id].searching || previews[m.id].generating || previews[m.id].activity.length > 0) ? (
                <>
                  {previews[m.id].activity.length > 0 && <Activity actions={previews[m.id].activity} live onOpenFile={onOpenFile} memory={memory} />}
                  <ToolImages chatId={m.chat_id} actions={previews[m.id].activity} />
                  {previews[m.id].generating && <Generating />}
                  {previews[m.id].text && <Reply text={previews[m.id].text} />}
                  {previews[m.id].searching && <Searching />}
                </>
              ) : (
                <>
                  {m.activity.length > 0 && <Activity actions={m.activity} live={false} onOpenFile={onOpenFile} memory={memory} />}
                  <ToolImages chatId={m.chat_id} actions={m.activity} />
                  {m.images.length > 0 && <Images images={m.images} fileUrl={fileUrl} />}
                  {messageConfirmation(m) ? (
                    <>
                      {questionLead(m) && <Reply text={questionLead(m)} />}
                      <ConfirmationPanel
                        widget={messageConfirmation(m)!}
                        draftKey={`${m.chat_id}:${messageConfirmation(m)!.id}`}
                        drafts={widgetDrafts}
                        disabledReason={m.widgetConflict ? "This question could not be synchronized. Reload the conversation before answering." : confirmationDisabled ||
                          (messageConfirmation(m)?.state === "pending" && pendingConfirmation(messages) !== messageConfirmation(m)?.id ? "This question is no longer active." : undefined)}
                        attempt={confirmationAttempts?.[`${m.chat_id}:${messageConfirmation(m)!.id}`]}
                        onAnswer={(value) => onConfirmation?.(m, value)}
                        onCheck={() => onCheckConfirmation?.(m)}
                      />
                    </>
                  ) : m.text && <Reply text={m.text} />}
                  {m.status === "complete" && m.sources.length > 0 && <Sources sources={m.sources} />}
                  {actions(m)}
                  <Status message={m} onRetry={(() => {
                    const prompt = messages.slice(0, messages.indexOf(m)).reverse().find((row) => row.role === "user");
                    return prompt && isConfirmationAnswer(prompt, messages) ? undefined : onRetry;
                  })()} />
                </>
              )}
              {m.mcp_effect_unknown && (
                <p className="mcp-effect-warning" role="alert">The server may have acted. Check it before trying again.</p>
              )}
            </div>
            {pointers?.filter((p) => p.message_id === m.id).map((p) => (
              <p key={p.job_id} className="row job-pointer">
                <a href={`/j/${encodeURIComponent(p.job_id)}`} dir="auto">Passed on to {p.title}</a>
              </p>
            ))}
            {cards(under.get(m.id))}
            </Fragment>
          ),
        )}
        {cards(loose)}
        {openReply && <CodingReply notice={openReply} onViewed={onCodingReplyViewed} onClose={() => setOpenReply(null)} />}
        {/* A review can arrive before the Run's admitted event, and needs no preview text. */}
        {!messages.some((m) => m.id === runId && (m.status !== "pending" || m.mcp_effect_unknown)) && (
          review ? (
            <div className="row assistant">
              <McpReviewCard
                key={JSON.stringify(review.approval)} view={mcpConsent} review={review}
                onDecision={onMcpDecision} onRetry={onMcpRetry}
              />
            </div>
          ) : (blocked || attempt) && (
            <div className="row assistant mcp-review">
              <McpDecisionStatus view={mcpConsent} onRetry={onMcpRetry} />
            </div>
          )
        )}
      </div>
    </div>
  );
}
