import type { ConfirmationValue } from "./confirmation";
import type { McpDecisionRequest } from "./mcpConsent";

export type Chat = {
  id: string;
  title: string | null;
  created_at_ms: number;
  updated_at_ms: number;
  /** model is null for chats created before Covalent recorded it. */
  model: string | null;
  /** effort is empty where the model takes none, and null where Covalent never recorded it. */
  effort: string | null;
  archived_at_ms: number | null;
  /** workspace names the chat's folder; chats made before folders have none. */
  workspace: string | null;
  /** Includes archived chats that are absent from the sidebar. */
  workspace_shared?: boolean;
  mcp_disabled?: string[];
  /** incognito chats live only in the server's memory and are never listed. */
  incognito?: boolean;
};

/** Model is one offered model: Sol 6.2 is a family and a version. Its efforts are the
 *  reasoning efforts it accepts, lowest first, and effort the one it runs at unless chosen. */
export type Model = {
  id: string;
  provider: string;
  family: string;
  version: string;
  efforts: string[];
  effort: string;
  note: string;
};

/** Personalization is what the user tells every chat about themselves. */
export type Personalization = {
  instructions: string;
  nickname: string;
  occupation: string;
  about: string;
};

/** GoogleConnection is the Google account chats can use, if any. */
export type GoogleConnection = {
  /** configured is false until the server has a Google client to sign in with. */
  configured: boolean;
  /** expired means Google ended the sign-in, so only a new one helps. */
  state: "disconnected" | "connected" | "expired";
  email: string | null;
  services: {
    alias: string;
    label: string;
    connected: boolean;
    /** opt_in services are off in a chat until turned on there. */
    opt_in: boolean;
  }[];
  /** redirect is the address to register with Google. */
  redirect: string;
};

/** CodingStatus is a sidebar snapshot of nonarchived chats that have had coding sessions.
 * Membership persists when idle, even when a session ended without a saved reply. */
export type CodingStatus = Record<string, { active: boolean; reply_ids: string[] }>;

export type MessageStatus = "pending" | "complete" | "failed" | "cancelled" | "interrupted";

export type Source = { url: string; title: string };

/** Image is a picture a reply made: a path in the chat's folder, or for an older chat a name
 *  served at `/api/images/{name}`. */
export type Image = { name: string; width: number; height: number };

/** ToolImage references media served by Covalent, not a URL supplied by a tool. */
export type ToolImage = { id: string; width: number; height: number; label?: string; captured_at_ms?: number };

/** Action is one tool call a reply made. */
export type Action = {
  call_id: string;
  tool: string;
  /** target is the path or search text the call names. */
  target: string | null;
  /** Files actually changed by a multi-file edit, including a partially failed edit. */
  targets?: string[];
  state: "working" | "done" | "failed" | "stopped";
  /** operation is what a file tool reported doing, such as "create" or "update". */
  operation: string | null;
  error: string | null;
  /** session is the re:agent coding Session a session_start or session_send reached, whose
   *  live view this row links to. Absent for other tools, other backends and older rows. */
  session?: string;
  /** memory is the ID of the fact a remember call pinned, for its Undo. */
  memory?: string;
  images?: ToolImage[];
  image_source?: { server: string; tool: string };
  image_unavailable?: boolean;
};

/** Fact is one thing pinned for every chat; at_ms is when it was saved or last edited. */
export type Fact = { id: string; text: string; at_ms: number };

/** Said is a message that a search of every chat found; date is its day, as YYYY-MM-DD. */
export type Said = { id: string; chat_id: string; chat: string | null; date: string; speaker: "user" | "assistant"; text: string };

/** Noted is a note taken of earlier chats, with the messages it rests on; date is when it was last said. */
export type Noted = { id: string; topic: string; text: string; date: string; said: Said[] };

/** Attachment is a file the user sent with a message, saved in the chat's folder. */
export type Attachment = { path: string; size: number };

/** FolderFile is one file in a chat's folder. */
export type FolderFile = { path: string; size: number; modified_at_ms: number };

/** Listing is a chat's files in path order; more says some were left out. */
export type Listing = { files: FolderFile[]; more: boolean };

export type Message = {
  id: string;
  chat_id: string;
  /** role is notice for a line about a re:agent session, which is not a reply. */
  role: "user" | "assistant" | "notice";
  /** The short notice links to an actual completed coding reply, loaded on demand. */
  has_coding_reply?: boolean;
  text: string;
  status: MessageStatus;
  reason: string | null;
  /** A dispatched MCP call may have changed external state; do not replay the prompt. */
  mcp_effect_unknown?: boolean;
  created_at_ms: number;
  /** sources lists the pages a reply cites from web search. */
  sources: Source[];
  /** images lists the pictures a reply made. */
  images: Image[];
  /** activity lists the tool calls a reply made. */
  activity: Action[];
  /** attachments lists the files the user sent with a message. */
  attachments: Attachment[];
  /** Validated at the rendering boundary; future or malformed widgets stay text only. */
  widget?: unknown;
  /** Durable widget-answer marker. Keep text/history intact; presentation uses the linked receipt. */
  confirmation_response?: { widget_id: string; value: ConfirmationValue; source: "button" | "text" | "voice" };
  /** Local-only protocol conflict: refresh, but never enable ambiguous controls. */
  widgetConflict?: boolean;
};

export type Choice = { label: string; cost: string | null };
export type Question = {
  id: string; text: string; options: Choice[]; state: "open" | "answered" | "withdrawn";
  answer: string | null; asked_at_ms: number; answered_at_ms: number | null;
};
export type Left = { low_ms: number; high_ms: number; at_ms: number; slipped: boolean };
export type Point = { label: string; value: number; outcome: "kept" | "dropped" | "open" | null; note: string | null };
export type Chart = { title: string; kind: "attempts" | "compare"; unit: string | null; goal: number | null; points: Point[] };
export type Item = { text: string; state: "todo" | "doing" | "done" | "stuck"; detail: string | null };
export type Items = { title: string; rows: Item[] };
export type HistoryLine = { at_ms: number; kind: "started" | "step" | "update" | "asked" | "answered" | "message" | "ended"; text: string };
export type Changes = { files: { path: string; added: number; removed: number; patch: string | null }[]; more: boolean };

/** Pointer stands under a reply that passed something on to a job with its card in another chat.
 *  title is the job's. */
export type Pointer = { message_id: string; job_id: string; title: string };

/** Job is one piece of work the chat gave a coding session, shown as a card. */
export type Job = {
  id: string;
  chat_id: string;
  /** message_id is the reply that started it, which the card sits under. */
  message_id: string | null;
  session_id: string;
  backend: string;
  /** name is the session's, and its branch's. */
  name: string;
  repo: string;
  title: string;
  /** lost means the session went away and nobody can tell what it did. */
  state: "working" | "waiting" | "finished" | "failed" | "stopped" | "lost";
  question?: Question | null;
  left?: Left | null;
  charts?: Chart[];
  items?: Items[];
  chat_title?: string | null;
  /** doing, done and total are the session's own words and count; action is its latest tool call. */
  doing: string | null;
  done: number | null;
  total: number | null;
  action: string | null;
  /** result and evidence are the session's own account of the ending; note is there without one. */
  result: string | null;
  evidence: string | null;
  note: string | null;
  /** git is what Covalent read in the worktree itself once the work ended. */
  git: {
    branch: string | null;
    uncommitted_files?: number;
    commits_ahead_of_default_branch?: number | null;
    pushed?: boolean | null;
    pull_request?: { url: string; number: number; state: string; title: string } | null;
  } | null;
  /** step is what was asked last, when that is not the title; earlier is what came before it. */
  step?: string | null;
  earlier?: { ask: string; outcome: string | null; at_ms: number }[];
  /** pull is the work's pull request as GitHub last described it. */
  pull?: Pull | null;
  /** closed_at_ms is when nothing was left to follow: merged, closed or dismissed. */
  closed_at_ms?: number | null;
  /** since_ms is when the current step began; notice_ids are the endings the chat was told of. */
  since_ms?: number;
  notice_ids?: string[];
  notice_id: string | null;
  has_reply: boolean;
  started_at_ms: number;
  ended_at_ms: number | null;
};

export type Pull = {
  url: string;
  number: number;
  state: string;
  status?: "merged" | "closed" | "conflicts" | "failing" | "running" | "draft" | "changes" | "review" | "ready" | "behind" | "open";
  passed?: number;
  running?: number;
  failing?: string[];
  /** head is the commit it ends at, and base the branch it goes into. */
  head?: string | null;
  base?: string | null;
};

/** Preview is a pending reply's text so far, numbered by its latest preview event. */
export type Preview = {
  seq: number;
  text: string;
  searching: boolean;
  generating: boolean;
  activity: Action[];
};

export type PreviewEvent = {
  type: "preview";
  chat_id: string;
  message_id: string;
  seq: number;
  restarted: boolean;
  text: string;
  searching: boolean;
  generating: boolean;
};

export type ServerEvent =
  | { type: "message"; message: Message }
  | { type: "admitted"; chat_id: string; messages: Message[] }
  | { type: "title"; chat_id: string; title: string }
  | PreviewEvent
  | { type: "activity"; chat_id: string; message_id: string; activity: Action[] }
  | { type: "archived"; chat_id: string }
  | { type: "deleted"; chat_id: string }
  | { type: "coding_status" }
  | { type: "job"; job: Job }
  | { type: "pointer"; chat_id: string; pointer: Pointer }
  /** memory says the pinned facts changed. */
  | { type: "memory" }
  /** connections says the servers chats can have changed. */
  | { type: "connections" }
  | { type: "mcp_servers"; chat_id: string; mcp_disabled: string[] }
  | { type: "mcp_consent"; chat_id: string; pending: boolean }
  | { type: "lagged" };

/** SessionRow is one line of a coding Session's transcript: the user's words, the agent's,
 *  a tool it used, or a note that earlier work was summarized. */
export type SessionRow = {
  key: string;
  role: "user" | "assistant" | "tool" | "summary";
  text: string;
  action: Action | null;
};

/** ApprovalRef is re:agent's exact reference to one workspace request, echoed back verbatim. */
export type ApprovalRef = {
  approval_id: string;
  run: { session: { session_id: string; instance_id: string }; run_id: string };
  deadline_at_ms: number;
};

/** Consent is a workspace request waiting for an answer: the folder the agent asks to use. */
export type Consent = {
  approval_id: string;
  path: string;
  /** missing means the folder does not exist yet; allowing reserves it, not creates it. */
  missing: boolean;
  plan: boolean;
  read_only: boolean;
  deadline_at_ms: number;
  approval: ApprovalRef;
};

export type ConsentState = "pending" | "allowed" | "denied" | "timed_out" | "cancelled" | "unavailable";

export type Approvals = { available: boolean; reason: string | null };

/** SessionView is everything a live session view shows, as of event `seq`. */
export type SessionView = {
  seq: number;
  session_id: string;
  name: string;
  repo: string;
  model: string;
  effort: string;
  /** live is true while a process serves the session. */
  live: boolean;
  state: string;
  rows: SessionRow[];
  run: { run_id: string; activity: string } | null;
  preview: string;
  approvals: Approvals;
  consent: Consent | null;
  resolved: { approval_id: string; state: ConsentState } | null;
};

export type SessionEvent =
  | { type: "snapshot"; seq: number; view: SessionView }
  | { type: "rows"; seq: number; rows: SessionRow[] }
  | { type: "preview"; seq: number; run_id: string; restarted: boolean; text: string }
  | { type: "status"; seq: number; state: string; run: SessionView["run"]; preview: string; consent: Consent | null; approvals: Approvals }
  | { type: "resolved"; seq: number; resolved: SessionView["resolved"]; consent: Consent | null }
  | { type: "approvals"; seq: number; approvals: Approvals };

export class ApiError extends Error {
  code: string;
  status: number;
  constructor(code: string, message: string, status = 0) {
    super(message);
    this.code = code;
    this.status = status;
  }
}

export async function request<T>(method: string, path: string, body?: unknown, options?: Pick<RequestInit, "cache" | "signal">): Promise<T> {
  const response = await fetch(path, {
    ...options,
    method,
    headers: body === undefined ? undefined : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  // The access token is missing or was changed; the sign-in page sets it again.
  if (response.status === 401) location.assign("/login");
  const data = await response.json().catch(() => ({}));
  if (!response.ok) {
    throw new ApiError(data.error ?? "http", data.message ?? `Request failed (${response.status})`, response.status);
  }
  return data as T;
}

export const api = {
  jobs: () => request<{ jobs: Job[] }>("GET", "/api/jobs").then((d) => d.jobs),
  job: (id: string) => request<{ job: Job; chat_title: string | null; history: HistoryLine[] }>("GET", `/api/jobs/${encodeURIComponent(id)}`),
  changes: (id: string) => request<Changes>("GET", `/api/jobs/${encodeURIComponent(id)}/changes`),
  answerJob: (chatId: string, jobId: string, questionId: string, answer: { option: number } | { text: string }) =>
    request<{ job: Job }>("POST", `/api/chats/${encodeURIComponent(chatId)}/jobs/${encodeURIComponent(jobId)}/answer`, { question_id: questionId, ...answer }).then((d) => d.job),
  messageJob: (chatId: string, jobId: string, requestId: string, text: string) =>
    request<{ job: Job }>("POST", `/api/chats/${encodeURIComponent(chatId)}/jobs/${encodeURIComponent(jobId)}/messages`, { request_id: requestId, text }).then((d) => d.job),
  chats: () => request<{ chats: Chat[]; fork_available?: boolean; mcp_servers?: string[]; mcp_opt_in?: string[] }>("GET", "/api/chats"),
  chat: (id: string) =>
    request<{ chat: Chat; messages: Message[]; previews: Record<string, Preview>; jobs?: Job[]; pointers?: Pointer[] }>("GET", `/api/chats/${id}`),
  mcpConsent: (id: string, signal: AbortSignal) =>
    request<unknown>("GET", `/api/chats/${encodeURIComponent(id)}/mcp-consent`, undefined, { signal, cache: "no-store" }),
  mcpDecide: (id: string, decision: McpDecisionRequest, signal: AbortSignal) =>
    request<unknown>("POST", `/api/chats/${encodeURIComponent(id)}/mcp-consent`, decision, { signal, cache: "no-store" }),
  codingStatus: () => request<{ chats: CodingStatus }>("GET", "/api/coding-status").then((d) => d.chats),
  codingReply: (chatId: string, noticeId: string) =>
    request<{ text: string }>("GET", `/api/chats/${chatId}/coding-replies/${noticeId}`).then((d) => d.text),
  /** models lists what the picker offers, and the model and effort of a chat nobody picked for. */
  models: () =>
    request<{ models: Model[]; default: string | null; default_effort: string | null }>("GET", "/api/models"),
  personalization: () =>
    request<{ personalization: Personalization }>("GET", "/api/personalization").then((d) => d.personalization),
  /** personalize saves every field and returns them as stored, trimmed. */
  personalize: (fields: Personalization) =>
    request<{ personalization: Personalization }>("PUT", "/api/personalization", fields).then(
      (d) => d.personalization,
    ),
  memory: () => request<{ facts: Fact[] }>("GET", "/api/memory").then((d) => d.facts),
  editFact: (id: string, text: string) => request<unknown>("PUT", `/api/memory/${id}`, { text }),
  /** forgetFact deletes a fact and the one it replaced. */
  forgetFact: (id: string) => request<unknown>("DELETE", `/api/memory/${id}`),
  /** undoFact takes back the saving of a fact, and brings back the one it replaced. */
  undoFact: (id: string) => request<unknown>("POST", `/api/memory/${id}/undo`),
  /** notes lists what was noted from earlier chats, the latest first. */
  notes: () => request<{ notes: Noted[] }>("GET", "/api/notes").then((d) => d.notes),
  /** removeNote deletes a note that is wrong, and keeps the messages it came from. */
  removeNote: (id: string) => request<unknown>("DELETE", `/api/notes/${id}`),
  searchHistory: (query: string) => request<{ results: Said[] }>("POST", "/api/history/search", { query }).then((d) => d.results),
  /** forgetMessages keeps messages from ever being found again; their chats still show them. */
  forgetMessages: (ids: string[]) => request<unknown>("POST", "/api/history/forget", { ids }),
  connections: () => request<{ google: GoogleConnection }>("GET", "/api/connections").then((d) => d.google),
  /** connectGoogle starts a sign-in and returns the Google page to open. */
  connectGoogle: (services: string[]) =>
    request<{ url: string }>("POST", "/api/connections/google", { services }).then((d) => d.url),
  /** disconnectGoogle reports whether Google ended its side too. */
  disconnectGoogle: () => request<{ revoked: boolean }>("DELETE", "/api/connections/google").then((d) => d.revoked),
  create: (model: string | null, effort: string | null, mcp_disabled?: string[], incognito = false) =>
    request<{ chat: Chat }>("POST", "/api/chats", incognito ? { model, effort, incognito } : { model, effort, mcp_disabled }).then((d) => d.chat),
  fork: (id: string, messageId: string) =>
    request<{ chat: Chat }>("POST", `/api/chats/${id}/fork`, { message_id: messageId }).then((d) => d.chat),
  setMcpServer: (id: string, server: string, enabled: boolean) =>
    request<{ chat: Chat }>("POST", `/api/chats/${id}/mcp-servers`, { server, enabled }).then((d) => d.chat),
  switchModel: (id: string, model: string, effort: string) =>
    request<{ chat: Chat }>("POST", `/api/chats/${id}/model`, { model, effort }).then((d) => d.chat),
  /** deleteChat erases a chat for good, and ends an incognito one. */
  deleteChat: (id: string) => request<object>("DELETE", `/api/chats/${id}`),
  archive: (id: string) => request<object>("POST", `/api/chats/${id}/archive`),
  /** send posts a message, naming files already uploaded; a spoken one asks for a reply meant
   *  to be heard. */
  send: (id: string, requestId: string, text: string, spoken = false, attachments: string[] = [], confirmationId?: string | null) =>
    request<{ messages: Message[] }>("POST", `/api/chats/${id}/messages`, {
      request_id: requestId,
      text,
      spoken,
      attachments,
      ...(confirmationId !== undefined ? { confirmation_id: confirmationId } : {}),
    }).then((d) => d.messages),
  /** sendNewWork posts what was typed in Work's box: work of its own, for a new session. */
  sendNewWork: (id: string, requestId: string, text: string) =>
    request<{ messages: Message[] }>("POST", `/api/chats/${id}/messages`, { request_id: requestId, text, new_work: true }).then((d) => d.messages),
  respond: (chatId: string, widgetId: string, requestId: string, value: ConfirmationValue) =>
    request<{ messages: Message[]; response_request_id: string }>("POST", `/api/chats/${encodeURIComponent(chatId)}/widgets/${encodeURIComponent(widgetId)}/responses`, {
      request_id: requestId,
      value,
    }),
  /** upload saves a file in the chat's folder and returns the path it was given, which may be
   *  numbered to keep an existing file. */
  upload: async (id: string, file: File): Promise<Attachment> => {
    const response = await fetch(`/api/chats/${id}/files/${encodeURIComponent(file.name)}`, {
      method: "PUT",
      headers: { "content-type": file.type || "application/octet-stream" },
      body: file,
    });
    const data = await response.json().catch(() => ({}));
    if (!response.ok) {
      const message = response.status === 413 ? `${file.name} is over the 20 MB limit.` : (data.message ?? `Upload failed (${response.status})`);
      throw new ApiError(data.error ?? "http", message);
    }
    return data as Attachment;
  },
  cancel: (id: string) => request<object>("POST", `/api/chats/${id}/cancel`),
  /** stopJob ends a job's work at once; its session can be given more later. */
  stopJob: (chatId: string, jobId: string) => request<object>("POST", `/api/chats/${chatId}/jobs/${jobId}/stop`),
  /** dismissJob puts an ended job's card away until its session is given more. */
  dismissJob: (chatId: string, jobId: string) => request<{ job: Job }>("POST", `/api/chats/${encodeURIComponent(chatId)}/jobs/${encodeURIComponent(jobId)}/dismiss`),
  /** mergeJob merges a job's pull request if it still ends at `head` and is ready. */
  mergeJob: (chatId: string, jobId: string, head: string) => request<{ job: Job }>("POST", `/api/chats/${encodeURIComponent(chatId)}/jobs/${encodeURIComponent(jobId)}/merge`, { head }),
  /** voice reports whether the server has what dictation and reading aloud need. */
  voice: () => request<{ available: boolean }>("GET", "/api/voice").then((d) => d.available),
  transcribe: async (recording: Blob) => {
    const response = await fetch("/api/transcribe", {
      method: "POST",
      headers: { "content-type": recording.type },
      body: recording,
    });
    const data = await response.json().catch(() => ({}));
    if (!response.ok) {
      throw new ApiError(data.error ?? "http", data.message ?? `Transcription failed (${response.status})`);
    }
    return data.text as string;
  },
  files: (id: string) => request<Listing>("GET", `/api/chats/${id}/files`),
  imageUrl: (name: string) => `/api/images/${name}`,
  toolImageUrl: (chatId: string, id: string) => `/api/chats/${encodeURIComponent(chatId)}/tool-images/${encodeURIComponent(id)}`,
  fileUrl: (chatId: string, path: string) =>
    `/api/chats/${chatId}/files/${path.split("/").map(encodeURIComponent).join("/")}`,
  speechUrl: (chatId: string, messageId: string) => `/api/chats/${chatId}/messages/${messageId}/speech`,
  sessionEventsUrl: (id: string) => `/api/coding-sessions/${id}/events`,
  /** sessionSend gives a coding session a message; queued says it waits for the turn in progress. */
  sessionSend: (id: string, requestId: string, text: string) =>
    request<{ queued: boolean }>("POST", `/api/coding-sessions/${id}/messages`, { request_id: requestId, text }),
  /** sessionDecide relays one answer to one exact workspace request; re:agent decides whether it counts. */
  sessionDecide: (id: string, requestId: string, approval: ApprovalRef, decision: "allow" | "deny") =>
    request<{ request_id: string }>("POST", `/api/coding-sessions/${id}/approvals/${approval.approval_id}`, {
      request_id: requestId,
      decision,
      approval,
    }),
};

/** Describe turns any thrown value into a sentence for a notice. */
export function describe(error: unknown): string {
  if (error instanceof ApiError && error.code === "blocked") {
    return "This chat can't continue after its last error. Start a new chat to keep going.";
  }
  // Fetch reports a network failure as a TypeError, with different wording in each browser.
  // Match only those messages: server errors and unrelated TypeErrors retain their details.
  if (error instanceof TypeError && /^(failed to fetch|load failed|networkerror when attempting to fetch resource\.?|network request failed|fetch failed|the internet connection appears to be offline\.?)$/i.test(error.message)) {
    return "Covalent could not be reached. Check your connection and try again.";
  }
  if (error instanceof Error) return error.message;
  return "Something went wrong.";
}
