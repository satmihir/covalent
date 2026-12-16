import assert from "node:assert/strict";
import { test } from "node:test";
import type { Message } from "./api.ts";
import { hideWidgetAnswer, mergeMessage, reconcile, type GenericWidget } from "./confirmation.ts";

const value = { environment: "staging", extras: ["examples"], notes: "Keep {braces}, quotes \"and\"\nall text." };
const receipt = { request_id: "answer", user_message_id: "answer", reply_message_id: "reply", value, source: "button" as const };
const widget = (): GenericWidget => ({
  type: "widget", version: 1, id: "question", revision: 3, state: "resolved", reason: null,
  prompt: "Choose preferences.", response: receipt,
  spec: { spoken: "Choose preferences.", components: [
    { type: "buttons", id: "environment", label: "Environment", options: [{ value: "staging", label: "Staging" }, { value: "production", label: "Production" }] },
    { type: "multi_choice", id: "extras", label: "Extras", options: [{ value: "examples", label: "Examples" }, { value: "sources", label: "Sources" }] },
    { type: "text_input", id: "notes", label: "Notes" },
  ] },
});
const row = (extra: Partial<Message> = {}): Message => ({
  id: "question-message", chat_id: "chat", role: "assistant", text: "Choose preferences.", status: "complete", reason: null,
  created_at_ms: 1, sources: [], images: [], activity: [], attachments: [], widget: widget(), ...extra,
});
const answer = (extra: Partial<Message> = {}): Message => row({
  id: "answer", role: "user", text: JSON.stringify(value), widget: undefined,
  confirmation_response: { widget_id: "question", value, source: "button" }, ...extra,
});

test("widget-answer markers suppress presentation only, without mutating stored JSON or source metadata", () => {
  for (const source of ["button", "text", "voice"] as const) {
    const question = row({ widget: { ...widget(), response: { ...receipt, source } } });
    const user = answer({ confirmation_response: { widget_id: "question", value, source } });
    const messages = [question, user, row({ id: "reply", widget: undefined, text: "Next reply" })];
    const original = structuredClone(messages);
    assert.equal(hideWidgetAnswer(user, messages), true);
    assert.deepEqual(messages, original);
    assert.equal(user.text, JSON.stringify(value));
  }
});

test("durable receipt links also hide legacy widget turns and Yes/No answers", () => {
  const legacy = answer({ confirmation_response: undefined });
  assert.equal(hideWidgetAnswer(legacy, [row(), legacy]), true);
  const question = row({ widget: { ...widget(), type: "confirmation", spec: undefined, response: { ...receipt, value: "yes" } } });
  // Legacy confirmations have no spec key at all.
  const { spec: _spec, ...binary } = question.widget as Record<string, unknown>;
  question.widget = binary;
  const yes = answer({ text: "yes", confirmation_response: { widget_id: "question", value: "yes", source: "button" } });
  assert.equal(hideWidgetAnswer(yes, [question, yes]), true);
});

test("orphaned, pending, malformed, conflicting or mismatched receipts never make an answer disappear", () => {
  const user = answer();
  const invalidOwners = [
    [],
    [row({ widget: { ...widget(), state: "pending", response: null } })],
    [row({ widget: { ...widget(), state: "submitting", response: { ...receipt, user_message_id: null, reply_message_id: null } } })],
    [row({ widget: { ...widget(), state: "unresolved", response: { ...receipt, user_message_id: null, reply_message_id: null } } })],
    [row({ widget: { ...widget(), version: 2 } })],
    [row({ widget: { ...widget(), spec: { spoken: "Unknown", components: [] } } })],
    [row({ widget: { ...widget(), response: { ...receipt, value: { environment: "invented" } } } })],
    [row({ widget: { ...widget(), response: { ...receipt, user_message_id: "another-answer" } } })],
    [row({ widget: { ...widget(), response: { ...receipt, request_id: "another-request" } } })],
    [row({ widgetConflict: true })],
    [row({ chat_id: "another-chat" })],
    [row({ status: "pending" })],
    [row(), row({ id: "duplicate-question" })],
  ];
  for (const owners of invalidOwners) assert.equal(hideWidgetAnswer(user, [...owners, user]), false, JSON.stringify(owners));
  const invalidMarkers: unknown[] = [null, {}, "widget-answer", { widget_id: "question", value },
    { widget_id: "other", value, source: "button" }, { widget_id: "question", value, source: "voice" },
    { widget_id: "question", value: { ...value, extras: [] }, source: "button" },
    { widget_id: "question", value, source: "button", extra: true }];
  for (const marker of invalidMarkers) {
    const malformed = answer({ confirmation_response: marker as Message["confirmation_response"] });
    assert.equal(hideWidgetAnswer(malformed, [row(), malformed]), false);
  }
  for (const extra of [{ role: "assistant" as const }, { status: "pending" as const }, { attachments: [{ path: "notes.txt" }] as Message["attachments"] }]) {
    const notAnswerOnly = answer(extra);
    assert.equal(hideWidgetAnswer(notAnswerOnly, [row(), notAnswerOnly]), false);
  }
});

test("ordinary JSON, clarifying transcripts and optimistic turns remain chat messages", () => {
  for (const text of [JSON.stringify(value), "the second one, I guess", "Maybe that one?", "{\"environment\":\"staging\"}"]) {
    const user = answer({ id: "ordinary", text, confirmation_response: undefined });
    assert.equal(hideWidgetAnswer(user, [row(), user]), false);
  }
  assert.equal(hideWidgetAnswer(answer(), [answer()]), false, "a marker alone is insufficient");
  assert.equal(hideWidgetAnswer(answer({ id: "local:answer" }), [row()]), false);
});

test("reconciled snapshots retain the frozen receipt; answer-first SSE stays visible until its widget arrives", () => {
  const pending = row({ widget: { ...widget(), revision: 1, state: "pending", response: null } });
  const user = answer();
  assert.equal(hideWidgetAnswer(user, [pending, user]), false);
  const final = mergeMessage(pending, row());
  assert.equal(hideWidgetAnswer(user, [final, user]), true);
  const raced = reconcile([pending, user], [final, user], "chat");
  assert.equal(hideWidgetAnswer(user, raced), true);
  const reloaded = structuredClone([row(), user]);
  assert.equal(hideWidgetAnswer(reloaded[1], reloaded), true);
  const conflict = mergeMessage(final, row({ widget: { ...widget(), response: { ...receipt, value: { ...value, extras: [] } } } }));
  assert.equal(hideWidgetAnswer(user, [conflict, user]), false);
});
