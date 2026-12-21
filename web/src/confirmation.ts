import type { Message } from "./api.ts";
import { equalWidgetData, normalizeWidget, widgetSpec, widgetValue, type WidgetSpec, type WidgetValue } from "./widget.ts";

export type ConfirmationValue = "yes" | "no" | WidgetValue;
export type ConfirmationSource = "button" | "text" | "voice";
type WidgetLifecycle = {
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
export type ConfirmationWidget = WidgetLifecycle & { type: "confirmation" };
export type GenericWidget = WidgetLifecycle & { type: "widget"; spec: WidgetSpec };
export type ConversationWidget = ConfirmationWidget | GenericWidget;

const object = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);
const nonempty = (value: unknown): value is string => typeof value === "string" && value.trim().length > 0;
const nullableId = (value: unknown) => value === null || nonempty(value);
const keys = (value: Record<string, unknown>, expected: string[]) => Object.keys(value).length === expected.length && expected.every((key) => key in value);

/** Network data is untrusted, including from a newer server. Unknown shapes are text only. */
export function confirmation(value: unknown): ConversationWidget | null {
  if (!object(value) || !["confirmation", "widget"].includes(value.type as string)) return null;
  const spec = value.type === "widget" ? widgetSpec(value.spec) : null;
  if (value.type === "widget" && !spec) return null;
  if (!keys(value, ["type", "version", "id", "revision", "prompt", "state", "response", "reason", ...(spec ? ["spec"] : [])]) ||
      value.version !== 1 || !nonempty(value.id) ||
      !Number.isSafeInteger(value.revision) || (value.revision as number) < 1 || !nonempty(value.prompt) ||
      new TextEncoder().encode(value.prompt).length > (spec ? 4096 : 2048) || /[\x00-\x08\x0b-\x1f\x7f-\x9f]/.test(value.prompt) ||
      !["pending", "submitting", "resolved", "stale", "unresolved"].includes(value.state as string) ||
      !(value.reason === null || ["superseded", "archived", "context_changed", "admission_rejected", "admission_unknown"].includes(value.reason as string))) return null;
  const response = value.response;
  if (response !== null && (!object(response) ||
      !keys(response, ["request_id", "value", "source", "user_message_id", "reply_message_id"]) ||
      !nonempty(response.request_id) || !(spec ? widgetValue(spec, response.value) : response.value === "yes" || response.value === "no") ||
      !["button", "text", "voice"].includes(response.source as string) ||
      !nullableId(response.user_message_id) || !nullableId(response.reply_message_id))) return null;
  if (value.state === "pending" && response !== null) return null;
  if (["submitting", "resolved", "unresolved"].includes(value.state as string) && response === null) return null;
  if (value.state === "resolved" && (!response || !nonempty(response.user_message_id) || !nonempty(response.reply_message_id))) return null;
  return value as ConversationWidget;
}

export function messageConfirmation(message: Message): ConversationWidget | null {
  return message.role === "assistant" && message.status === "complete" ? confirmation(message.widget) : null;
}

/** Match Rust str::trim exactly, including U+0085 and excluding U+FEFF. */
export function trimConversationText(text: string): string {
  return text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
}

/** Only a whole, attachment-free Yes/No is a bound answer. Keep aligned with the server. */
export function confirmationValue(text: string, attachments = 0): "yes" | "no" | null {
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

const terminal = (widget: ConversationWidget) => ["resolved", "stale", "unresolved"].includes(widget.state);
const same = (a: ConversationWidget, b: ConversationWidget) => equalWidgetData(a, b);

/** Classify against the utterance/draft's captured question, not whichever question is now latest. */
export function boundAnswerValue(messages: Message[], id: string | null, text: string, attachments = 0): ConfirmationValue | null {
  if (attachments) return null;
  const widget = messages.map(messageConfirmation).find((widget) => widget?.id === id);
  return widget?.type === "widget" ? normalizeWidget(widget.spec, text) : confirmationValue(text);
}

/** Natural spoken widget answers stay bound even when only the server can interpret them.
 * This only classifies routing, never guesses a structured answer or checks freshness. */
export function shouldBindAnswer(messages: Message[], id: string | null, text: string, attachments = 0, spoken = false): boolean {
  if (attachments) return false;
  const widget = messages.map(messageConfirmation).find((widget) => widget?.id === id);
  return (spoken && widget?.type === "widget" && !!trimConversationText(text)) ||
    boundAnswerValue(messages, id, text) !== null;
}

export function validAnswerValue(widget: ConversationWidget, value: unknown): value is ConfirmationValue {
  return widget.type === "widget" ? widgetValue(widget.spec, value) : value === "yes" || value === "no";
}
export { equalWidgetData };

/** Full-message SSE and GET share one merge rule. A conflicting revision fails closed. */
export function mergeMessage(seen: Message, incoming: Message): Message {
  const latest = incoming.status === "pending" && seen.status !== "pending" ? seen : incoming;
  // Once known, an uncertain external effect cannot be cleared by an older snapshot.
  const base = (seen.mcp_effect_unknown || incoming.mcp_effect_unknown) && !latest.mcp_effect_unknown
    ? { ...latest, mcp_effect_unknown: true } : latest;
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

/** Hide presentation only when a stored, renderable widget already presents this answer.
 * confirmation_response is the durable widget-answer marker, not a replacement for text.
 * Older rows can use the widget's receipt link. Orphaned/conflicting/malformed data stays
 * visible: a pending widget plus an invisible answer must never look unanswered. */
export function widgetAnswerPresentation(messages: Message[]): (message: Message) => boolean {
  // Decode each widget once per thread render, not once per user row in a long history.
  const owners = new Map<string, { row: Message; widget: ConversationWidget }[]>();
  const key = (chatId: string, id: string) => JSON.stringify([chatId, id]);
  for (const row of messages) {
    const widget = messageConfirmation(row);
    const id = widget?.response?.user_message_id;
    if (!widget || !id) continue;
    const address = key(row.chat_id, id);
    owners.set(address, [...(owners.get(address) ?? []), { row, widget }]);
  }
  return (message) => {
    if (message.role !== "user" || message.status !== "complete" || message.attachments.length) return false;
    const matches = owners.get(key(message.chat_id, message.id));
    if (matches?.length !== 1 || matches[0].row.widgetConflict) return false;
    const { widget } = matches[0];
    const response = widget.response;
    if (widget.state !== "resolved" || !response || response.request_id !== message.id) return false;
    const marker: unknown = message.confirmation_response;
    return marker === undefined || (object(marker) && keys(marker, ["widget_id", "value", "source"]) &&
      marker.widget_id === widget.id && marker.source === response.source &&
      validAnswerValue(widget, marker.value) && equalWidgetData(marker.value, response.value));
  };
}

export function hideWidgetAnswer(message: Message, messages: Message[]): boolean {
  return widgetAnswerPresentation(messages)(message);
}

/** Receipt links, not the failed continuation's status, decide whether an answer can be resent. */
export function isConfirmationAnswer(message: Message, messages: Message[]): boolean {
  return message.confirmation_response !== undefined || messages.some((m) => messageConfirmation(m)?.response?.user_message_id === message.id);
}

export type ConfirmationAttempt = { requestId: string; value: ConfirmationValue; state: "sending" | "checking" | "retry" | "closed"; error?: string };
