import assert from "node:assert/strict";
import { test } from "node:test";
import type { Message } from "./api.ts";
import { trimConversationText, confirmation, confirmationValue, isConfirmationAnswer, mergeMessage, messageConfirmation, pendingConfirmation, reconcile, upsert, type ConfirmationWidget } from "./confirmation.ts";

const widget = (changes: Partial<ConfirmationWidget> = {}): ConfirmationWidget => ({
  type: "confirmation", version: 1, id: "question", revision: 1, prompt: "Use the shorter explanation?",
  state: "pending", response: null, reason: null, ...changes,
});
const message = (changes: Partial<Message> = {}): Message => ({
  id: "assistant", chat_id: "chat", role: "assistant", text: "Use the shorter explanation?\n\nReply Yes or No.",
  status: "complete", reason: null, created_at_ms: 1, sources: [], images: [], activity: [], attachments: [], widget: widget(), ...changes,
});
const receipt = { request_id: "request", value: "yes" as const, source: "button" as const, user_message_id: "answer", reply_message_id: "continuation" };
const resolved = () => message({ widget: widget({ revision: 3, state: "resolved", response: receipt }) });

test("widget decoding accepts the explicit wire shape and rejects unknown or incomplete data", () => {
  assert.deepEqual(confirmation(widget()), widget());
  for (const invalid of [null, [], "confirmation", {}, { ...widget(), type: "form" }, { ...widget(), version: 2 },
    { ...widget(), revision: 0 }, { ...widget(), revision: 1.5 }, { ...widget(), revision: Number.MAX_SAFE_INTEGER + 1 },
    { ...widget(), state: "approved" }, { ...widget(), prompt: " " }, { ...widget(), prompt: "\0" },
    { ...widget(), prompt: "é".repeat(1025) }, { ...widget(), prompt: "\x7f" }, { ...widget(), prompt: "\u0085" },
    { ...widget(), reason: "model supplied reason" }, { ...widget(), callback: "execute" },
    { ...widget(), response: undefined }, { ...widget(), state: "submitting" },
    { ...widget(), state: "unresolved" }, { ...widget(), state: "resolved", response: { ...receipt, user_message_id: null } },
    { ...widget(), response: receipt }, { ...widget(), state: "resolved", response: { ...receipt, value: "allow" } },
  ]) assert.equal(confirmation(invalid), null, JSON.stringify(invalid));
  assert.ok(confirmation(widget({ prompt: "é".repeat(1024) })));
  assert.ok(confirmation(widget({ prompt: "line one\n\tline two" })));
  assert.ok(confirmation(widget({ state: "unresolved", response: { ...receipt, user_message_id: null, reply_message_id: null } })));
});

test("only finished assistant rows render widget metadata", () => {
  assert.ok(messageConfirmation(message()));
  for (const status of ["pending", "failed", "interrupted", "cancelled"] as const) assert.equal(messageConfirmation(message({ status })), null);
  assert.equal(messageConfirmation(message({ role: "user" })), null);
  assert.equal(messageConfirmation(message({ role: "notice" })), null);
});

test("binary classification matches the deliberately narrow server classifier", () => {
  for (const text of ["yes", " YES ", "\u2003Yes!\u2003", "yes.", "Yes?", "\u0085Yes\u0085"]) assert.equal(confirmationValue(text), "yes");
  for (const text of ["no", "NO!", " No. "]) assert.equal(confirmationValue(text), "no");
  for (const text of ["y", "sure", "yes please", "yes, but not yet", "yes!!", "yes .", '"yes"', "`yes`", "yes…", "yes\nno", "\ufeffyes\ufeff", ""]) {
    assert.equal(confirmationValue(text), null, text);
  }
  assert.equal(confirmationValue("Yes", 1), null);
});

test("draft binding can only select the current foreground pending question", () => {
  assert.equal(pendingConfirmation([message()]), "question");
  assert.equal(pendingConfirmation([message(), message({ id: "notice", role: "notice", widget: undefined })]), "question");
  assert.equal(pendingConfirmation([message(), message({ id: "user", role: "user", widget: undefined })]), null);
  assert.equal(pendingConfirmation([resolved()]), null);
  assert.equal(pendingConfirmation([message({ widgetConflict: true })]), null);
  assert.equal(pendingConfirmation([]), null);
});

test("SSE updates and racing snapshots cannot reopen a terminal question", () => {
  for (const state of ["resolved", "stale", "unresolved"] as const) {
    const terminal = message({ widget: widget({ state, revision: 3, response: state === "stale" ? null : receipt }) });
    for (const old of [message(), message({ widget: undefined }), message({ status: "pending", widget: undefined })]) {
      assert.deepEqual(upsert([terminal], old)[0].widget, terminal.widget);
      assert.deepEqual(reconcile([old], [terminal], "chat")[0].widget, terminal.widget);
    }
    const regression = mergeMessage(terminal, message({ widget: widget({ revision: 4 }) }));
    assert.equal(regression.widgetConflict, true);
    assert.deepEqual(regression.widget, terminal.widget);
  }
});

test("a higher valid revision wins and repeat events are inert", () => {
  const final = resolved();
  const merged = mergeMessage(message(), final);
  assert.deepEqual(merged.widget, final.widget);
  assert.deepEqual(upsert([merged], final), [merged]);
  assert.equal(pendingConfirmation(upsert([merged], final)), null);
});

test("equal revision conflicts disable, and subsequent identical events do not erase the conflict", () => {
  const changed = message({ widget: widget({ prompt: "A different proposal?" }) });
  const conflict = mergeMessage(message(), changed);
  assert.equal(conflict.widgetConflict, true);
  assert.equal(mergeMessage(conflict, message()).widgetConflict, true);
  assert.equal(pendingConfirmation([conflict]), null);
  assert.equal(mergeMessage(conflict, resolved()).widgetConflict, undefined);
  assert.equal(mergeMessage(message(), message({ widget: widget({ id: "different-id" }) })).widgetConflict, true);
});

test("malformed full-message updates fall back to text without re-enabling controls", () => {
  const malformed = mergeMessage(message(), message({ widget: { type: "unknown", version: 9 } }));
  assert.equal(messageConfirmation(malformed), null);
  assert.equal(malformed.widgetConflict, true);
  assert.equal(mergeMessage(malformed, message()).widgetConflict, true);
});

test("snapshot reconciliation retains raced admitted rows, skips optimistic pairs, and stays ordered", () => {
  const answer = message({ id: "answer", role: "user", widget: undefined, created_at_ms: 2 });
  const reply = message({ id: "continuation", widget: undefined, status: "pending", created_at_ms: 3 });
  const local = [resolved(), answer, reply, message({ id: "attempt", role: "user", created_at_ms: 4 }), message({ id: "local:attempt", status: "pending", created_at_ms: 5 })];
  assert.deepEqual(reconcile([message()], local, "chat").map((m) => m.id), ["assistant", "answer", "continuation"]);
  assert.deepEqual(reconcile([], local, "another-chat"), []);
});

test("confirmation answers never become fresh Retry messages after a failed continuation", () => {
  const answer = message({ id: "answer", role: "user", widget: undefined });
  assert.equal(isConfirmationAnswer(answer, [resolved(), answer]), true);
  assert.equal(isConfirmationAnswer({ ...answer, confirmation_response: { widget_id: "question", value: "yes", source: "text" } }, [answer]), true);
  assert.equal(isConfirmationAnswer({ ...answer, id: "ordinary" }, [resolved()]), false);
});


test("conversation whitespace matches Rust instead of JavaScript trim at every input boundary", () => {
  const whitespace = "\u0009\u000a\u000b\u000c\u000d\u0020\u0085\u00a0\u1680\u2000\u2001\u2002\u2003\u2004\u2005\u2006\u2007\u2008\u2009\u200a\u2028\u2029\u202f\u205f\u3000";
  assert.equal(trimConversationText(`${whitespace}Yes${whitespace}`), "Yes");
  assert.equal(confirmationValue(`${whitespace}Yes${whitespace}`), "yes");
  assert.equal(trimConversationText("\ufeffYes\ufeff"), "\ufeffYes\ufeff");
  assert.equal(confirmationValue(trimConversationText("\ufeffYes\ufeff")), null);
  assert.equal(trimConversationText("\u0085Yes"), "Yes");
});
