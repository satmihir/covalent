// @ts-nocheck — node:test is provided by Node's test runner, not the web build.
import assert from "node:assert/strict";
import test from "node:test";
import { answerError, apply, liveSessions, remaining, resolvedText, sessionPath } from "./sessionView.ts";

const view = (seq, extra = {}) => ({
  seq, session_id: "0123456789abcdef", name: "fix-it", repo: "me/proj", model: "m", effort: "high",
  live: true, state: "idle", rows: [], run: null, preview: "",
  approvals: { available: true, reason: null }, consent: null, resolved: null, ...extra,
});

test("only a sixteen-hex session ID opens a live view", () => {
  assert.equal(sessionPath("/s/0123456789abcdef"), "0123456789abcdef");
  assert.equal(sessionPath("/s/0123456789abcdef/"), "0123456789abcdef");
  for (const path of ["/", "/s/", "/s/0123456789ABCDEF", "/s/native-0123456789", "/s/0123456789abcdef0", "/x/0123456789abcdef"]) {
    assert.equal(sessionPath(path), null, path);
  }
});

test("a snapshot replaces the view and older changes are skipped", () => {
  let state = apply(null, { type: "rows", seq: 1, rows: [{ key: "e0", role: "user", text: "lost", action: null }] });
  assert.equal(state, null);
  state = apply(state, { type: "snapshot", seq: 5, view: view(5) });
  // A change the snapshot already holds, as after a lagged tab is handed a new one.
  state = apply(state, { type: "preview", seq: 5, run_id: "r", restarted: false, text: "twice" });
  assert.equal(state.seq, 5);
  state = apply(state, { type: "status", seq: 6, state: "working", run: { run_id: "r", activity: "model" }, preview: "", consent: null, approvals: { available: true, reason: null } });
  state = apply(state, { type: "preview", seq: 7, run_id: "r", restarted: false, text: "Hel" });
  state = apply(state, { type: "preview", seq: 8, run_id: "r", restarted: false, text: "lo" });
  state = apply(state, { type: "preview", seq: 8, run_id: "r", restarted: false, text: "lo" });
  assert.equal(state.preview, "Hello");
  state = apply(state, { type: "preview", seq: 9, run_id: "r", restarted: true, text: "Again" });
  assert.equal(state.preview, "Again");
  state = apply(state, { type: "preview", seq: 10, run_id: "old", restarted: false, text: "stale run" });
  assert.equal(state.preview, "Again");
});

test("rows are updated in place by key and new ones are added at the end", () => {
  let state = view(1, { rows: [{ key: "e0", role: "user", text: "go", action: null }] });
  const call = (s) => ({ key: "ca", role: "tool", text: "", action: { call_id: "a", tool: "read_file", target: "x", state: s, operation: null, error: null } });
  state = apply(state, { type: "rows", seq: 2, rows: [call("working")] });
  state = apply(state, { type: "rows", seq: 3, rows: [call("done"), { key: "e3", role: "assistant", text: "ok", action: null }] });
  assert.deepEqual(state.rows.map((r) => r.key), ["e0", "ca", "e3"]);
  assert.equal(state.rows[1].action.state, "done");
});

test("a resolved request clears the prompt and keeps re:agent's state", () => {
  const consent = { approval_id: "a1", path: "/x", missing: false, plan: false, read_only: false, deadline_at_ms: 0, approval: {} };
  let state = view(1, { consent });
  state = apply(state, { type: "resolved", seq: 2, resolved: { approval_id: "a1", state: "denied" }, consent: null });
  assert.equal(state.consent, null);
  assert.deepEqual(state.resolved, { approval_id: "a1", state: "denied" });
});

test("an outcome is credited to this tab only for its own matching answer", () => {
  assert.match(resolvedText("allowed", "a1", { approvalId: "a1", decision: "allow" }), /^Allowed\./);
  assert.match(resolvedText("allowed", "a1", { approvalId: "a1", decision: "deny" }), /^Allowed in another view/);
  assert.match(resolvedText("denied", "a1", null), /^Denied in another view/);
  assert.match(resolvedText("denied", "a2", { approvalId: "a1", decision: "deny" }), /another view/);
  assert.match(resolvedText("timed_out", "a1", null), /timed out/);
  assert.match(resolvedText("cancelled", "a1", null), /ended with its turn/);
  assert.match(resolvedText("unavailable", "a1", null), /withdrawn/);
});

test("refused answers say they were not applied", () => {
  for (const code of ["conflict", "not_found", "expired", "cancelled", "no_owner"]) {
    assert.match(answerError(code, "raw"), /^Not applied/);
  }
  assert.equal(answerError("unavailable", "The socket closed."), "The socket closed.");
});

test("the deadline reads in minutes, then seconds", () => {
  assert.equal(remaining(300_000, 0), "5 min left");
  assert.equal(remaining(61_000, 0), "2 min left");
  assert.equal(remaining(59_500, 0), "1 min left");
  assert.equal(remaining(58_200, 0), "59 s left");
  assert.equal(remaining(1_000, 5_000), "0 s left");
});

test("a reply links each session it reached once, naming them when there are several", () => {
  const act = (target, session) => ({ call_id: target, tool: "session_send", target, state: "done", operation: null, error: null, ...(session ? { session } : {}) });
  assert.deepEqual(liveSessions([act("fix-it", "a"), act("fix-it", "a"), act("claude", undefined)]), [
    { id: "a", label: "Open live session view" },
  ]);
  assert.deepEqual(liveSessions([act("fix-it", "a"), act("other", "b"), act("fix-it", "a")]), [
    { id: "a", label: "Open live session view for fix-it" },
    { id: "b", label: "Open live session view for other" },
  ]);
  assert.deepEqual(liveSessions([act("claude", undefined), act("older", undefined)]), []);
});
