// @ts-nocheck — node:test is provided by Node's test runner, not the web build.
import assert from "node:assert/strict";
import test from "node:test";
import { canDecide, canRetryDecision, emptyConsent, escapeReviewText, McpConsentState } from "./mcpConsent.ts";
import { mergeMessage } from "./confirmation.ts";

const arguments_json = '{"exact":9007199254740993,"line":"a\\nb","format":"\u202e","markup":"<img>"}';
const review = (approval_id = "approval-1", instance_id = "opening-1", deadline_at_ms = Date.now() + 60_000) => ({
  approval: { approval_id, run: { run_id: "reply", session: { session_id: "chat", instance_id } }, deadline_at_ms },
  call_id: `call-${approval_id}`, server: "home", endpoint: "https://home.arpa/mcp", auth_mode: "anonymous", tool: "lookup",
  revision: "rev", arguments_json,
});

function fixture(t, deps = {}) {
  const f = { pending: review(), received: [] };
  const state = new McpConsentState({
    get: async () => ({ pending: f.pending }),
    post: async (_id, request) => { f.received.push(request); return { receipt: request }; },
    rejected: (error) => error.code === "conflict",
    publish() {},
    ...deps,
  });
  state.select("chat");
  t.after(() => state.select(null));
  return { state, f };
}

const tick = () => new Promise(setImmediate);

test("a review keeps the original JSON string, and incomplete or expired reviews cannot be approved", async (t) => {
  const { state, f } = fixture(t);
  await state.refresh();
  assert.equal(state.view.review.arguments_json, arguments_json);
  assert.equal(escapeReviewText(arguments_json), '{"exact":9007199254740993,"line":"a\\nb","format":"\\u202e","markup":"<img>"}');
  assert.equal(escapeReviewText("a\u0000\u0085\u2028\u2066b"), "a\\u0000\\u0085\\u2028\\u2066b");
  assert.equal(canDecide(state.view), true);

  f.pending = { ...review("broken"), arguments_json: '{"unclosed":' };
  await state.refresh(true, true);
  assert.equal(state.view.blocked, true);
  assert.equal(canDecide(state.view), false);
  await state.decide(state.view.review, "allow_once");
  assert.deepEqual(f.received, []);

  f.pending = review("expired", "opening-1", Date.now() - 1);
  await state.refresh(true);
  assert.equal(state.view, emptyConsent);
});

test("an uncertain POST with no pending card may only resend its identical receipt body", async (t) => {
  const { state, f } = fixture(t, {
    post: async (_id, request) => {
      f.received.push(request);
      f.pending = null;
      if (f.received.length === 1) throw new TypeError("lost response");
      return { receipt: request };
    },
  });
  await state.refresh();
  const displayed = state.view.review;
  await state.decide(displayed, "allow_once");
  await tick();
  assert.equal(state.view.review, null);
  assert.equal(canRetryDecision(state.view), true);
  await state.decide(displayed, "deny");
  assert.equal(f.received.length, 1);
  await state.retry(state.view.attempt);
  assert.deepEqual(f.received[1], f.received[0]);
  assert.deepEqual(f.received[0], { request_id: f.received[0].request_id, approval: displayed.approval, decision: "allow_once" });
  assert.equal(state.view, emptyConsent);
});

test("a new approval replaces an uncertain decision and requires a fresh request ID", async (t) => {
  const { state, f } = fixture(t, {
    post: async (_id, request) => {
      f.received.push(request);
      if (f.received.length === 1) throw new TypeError("lost response");
      f.pending = null;
      return { receipt: request };
    },
  });
  await state.refresh();
  await state.decide(state.view.review, "allow_once");
  await tick();
  const old = state.view.attempt;
  assert.equal(canRetryDecision(state.view), true);
  f.pending = review("approval-2");
  await state.refresh(true, true);
  assert.equal(canDecide(state.view), true);
  await state.retry(old);
  assert.equal(f.received.length, 1);
  await state.decide(state.view.review, "deny");
  assert.notEqual(f.received[1].request_id, f.received[0].request_id);
  assert.equal(f.received[1].approval.approval_id, "approval-2");
  assert.equal(f.received[1].decision, "deny");
});

test("a definite conflict refreshes but never enables another decision for the same reference", async (t) => {
  const { state, f } = fixture(t, {
    post: async (_id, request) => {
      f.received.push(request);
      throw Object.assign(new Error("Already decided"), { code: "conflict" });
    },
  });
  await state.refresh();
  const displayed = state.view.review;
  await state.decide(displayed, "deny");
  await tick();
  assert.equal(canDecide(state.view), false);
  assert.equal(canRetryDecision(state.view), false);
  await state.decide(displayed, "allow_once");
  assert.equal(f.received.length, 1);
  f.pending = null;
  await state.refresh(true);
  assert.equal(state.view, emptyConsent);
});

test("late reads from a previous selection or opening cannot replace the current review", async (t) => {
  const reads = [];
  const { state } = fixture(t, {
    get: (_id, signal) => new Promise((resolve) => reads.push({ signal, resolve })),
  });
  const old = state.refresh();
  state.select("other-chat");
  state.select("chat");
  assert.equal(reads[0].signal.aborted, true);
  const next = state.refresh();
  reads[1].resolve({ pending: review("new", "opening-2") });
  await next;
  reads[0].resolve({ pending: review("old") });
  await old;
  assert.equal(state.view.review.approval.approval_id, "new");
});

test("a stale message snapshot cannot remove a known MCP effect warning", () => {
  const message = { role: "assistant", status: "cancelled", mcp_effect_unknown: true };
  assert.equal(mergeMessage(message, { role: "assistant", status: "cancelled" }).mcp_effect_unknown, true);
  assert.equal(mergeMessage(message, { role: "assistant", status: "pending", mcp_effect_unknown: false }).mcp_effect_unknown, true);
});

test("cancellation, then a terminal reply, discard in-flight consent without a replay", async (t) => {
  let posted;
  let finishPost;
  const { state } = fixture(t, {
    post: (_id, body, signal) => {
      posted = { body, signal };
      return new Promise((resolve) => { finishPost = resolve; });
    },
  });
  await state.refresh();
  const posting = state.decide(state.view.review, "allow_once");
  state.beginCancel("reply");
  assert.equal(posted.signal.aborted, true);
  await state.refresh(true, true);
  assert.equal(state.view, emptyConsent);
  state.end("reply");
  state.resume("reply");
  finishPost({ receipt: posted.body });
  await posting;
  await state.refresh();
  assert.equal(state.view, emptyConsent);
});
