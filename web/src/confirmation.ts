import type { Message } from "./api.ts";

export type ConfirmationValue = "yes" | "no";
export type ConfirmationSource = "button" | "text" | "voice";
export type ConfirmationWidget = {
  type: "confirmation";
  version: 1;
  id: string;
  revision: number;
  prompt: string;
  state: "pending" | "submitting" | "resolved" | "stale" | "unresolved";
  response: null | {
    request_id: string;
    value: ConfirmationValue;
    source: ConfirmationSource;
    user_message_id: string | null;
    reply_message_id: string | null;
  };
  reason: string | null;
};

const object = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);
const nonempty = (value: unknown): value is string => typeof value === "string" && value.trim().length > 0;
const nullableId = (value: unknown) => value === null || nonempty(value);
const keys = (value: Record<string, unknown>, expected: string[]) => Object.keys(value).length === expected.length && expected.every((key) => key in value);

/** Network data is untrusted, including from a newer server. Unknown shapes are text only. */
export function confirmation(value: unknown): ConfirmationWidget | null {
  if (!object(value) || !keys(value, ["type", "version", "id", "revision", "prompt", "state", "response", "reason"]) ||
      value.type !== "confirmation" || value.version !== 1 || !nonempty(value.id) ||
      !Number.isSafeInteger(value.revision) || (value.revision as number) < 1 || !nonempty(value.prompt) ||
      new TextEncoder().encode(value.prompt).length > 2048 || /[\x00-\x08\x0b-\x1f\x7f-\x9f]/.test(value.prompt) ||
      !["pending", "submitting", "resolved", "stale", "unresolved"].includes(value.state as string) ||
      !(value.reason === null || ["superseded", "archived", "context_changed", "admission_rejected", "admission_unknown"].includes(value.reason as string))) return null;
  const response = value.response;
  if (response !== null && (!object(response) ||
      !keys(response, ["request_id", "value", "source", "user_message_id", "reply_message_id"]) ||
      !nonempty(response.request_id) || !["yes", "no"].includes(response.value as string) ||
      !["button", "text", "voice"].includes(response.source as string) ||
      !nullableId(response.user_message_id) || !nullableId(response.reply_message_id))) return null;
  if (value.state === "pending" && response !== null) return null;
  if (["submitting", "resolved", "unresolved"].includes(value.state as string) && response === null) return null;
  if (value.state === "resolved" && (!response || !nonempty(response.user_message_id) || !nonempty(response.reply_message_id))) return null;
  return value as ConfirmationWidget;
}

export function messageConfirmation(message: Message): ConfirmationWidget | null {
  return message.role === "assistant" && message.status === "complete" ? confirmation(message.widget) : null;
}

/** Match Rust str::trim exactly, including U+0085 and excluding U+FEFF. */
export function trimConversationText(text: string): string {
  return text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
}

/** Only a whole, attachment-free Yes/No is a bound answer. Keep aligned with the server. */
export function confirmationValue(text: string, attachments = 0): ConfirmationValue | null {
  if (attachments) return null;
  const value = trimConversationText(text).replace(/[.!?]$/, "").toLowerCase();
  return value === "yes" || value === "no" ? value : null;
}

export function pendingConfirmation(messages: Message[]): string | null {
  const foreground = messages.filter((m) => m.role !== "notice");
  const latest = foreground.at(-1);
  if (!latest || latest.widgetConflict) return null;
  const widget = messageConfirmation(latest);
  return widget?.state === "pending" ? widget.id : null;
}

const terminal = (widget: ConfirmationWidget) => ["resolved", "stale", "unresolved"].includes(widget.state);
const same = (a: ConfirmationWidget, b: ConfirmationWidget) =>
  a.id === b.id && a.revision === b.revision && a.prompt === b.prompt && a.state === b.state && a.reason === b.reason &&
  a.response?.request_id === b.response?.request_id && a.response?.value === b.response?.value &&
  a.response?.source === b.response?.source && a.response?.user_message_id === b.response?.user_message_id &&
  a.response?.reply_message_id === b.response?.reply_message_id;

/** Full-message SSE and GET share one merge rule. A conflicting revision fails closed. */
export function mergeMessage(seen: Message, incoming: Message): Message {
  const base = incoming.status === "pending" && seen.status !== "pending" ? seen : incoming;
  const old = messageConfirmation(seen);
  const next = messageConfirmation(incoming);
  if (!old) return seen.widgetConflict ? { ...base, widgetConflict: true } : base;
  if (incoming.widget === undefined || incoming.status === "pending") return { ...base, widget: old, widgetConflict: seen.widgetConflict };
  if (!next) return { ...base, widgetConflict: true };
  if (next.id !== old.id) return { ...base, widget: old, widgetConflict: true };
  if (next.revision < old.revision) return { ...base, widget: old, widgetConflict: seen.widgetConflict };
  if ((next.revision === old.revision && !same(old, next)) || (terminal(old) && next.state !== old.state)) {
    return { ...base, widget: old, widgetConflict: true };
  }
  return { ...base, widget: next, widgetConflict: next.revision === old.revision ? seen.widgetConflict : undefined };
}

export function upsert(list: Message[], message: Message): Message[] {
  const index = list.findIndex((m) => m.id === message.id);
  if (index < 0) return [...list, message];
  const next = list.slice();
  next[index] = mergeMessage(list[index], message);
  return next;
}

export function reconcile(server: Message[], local: Message[], chatId: string): Message[] {
  const byId = new Map(local.map((m) => [m.id, m]));
  const optimistic = new Set(local.filter((m) => m.id.startsWith("local:")).flatMap((m) => [m.id, m.id.slice(6)]));
  const next = server.map((message) => {
    const seen = byId.get(message.id);
    byId.delete(message.id);
    return seen ? mergeMessage(seen, message) : message;
  });
  for (const message of byId.values()) {
    if (message.chat_id === chatId && !optimistic.has(message.id)) next.push(message);
  }
  return next.sort((a, b) => a.created_at_ms - b.created_at_ms);
}

/** Receipt links, not the failed continuation's status, decide whether an answer can be resent. */
export function isConfirmationAnswer(message: Message, messages: Message[]): boolean {
  return message.confirmation_response !== undefined || messages.some((m) => messageConfirmation(m)?.response?.user_message_id === message.id);
}

export type ConfirmationAttempt = { requestId: string; value: ConfirmationValue; state: "sending" | "checking" | "retry" | "closed"; error?: string };
