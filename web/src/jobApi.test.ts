import assert from "node:assert/strict";
import test from "node:test";
import { api, ApiError, describe } from "./api.ts";
import { historyTime, orderedHistory, patchKind, steerAttempt, usefulNote } from "./work/jobParts.ts";

test("job calls use the API's paths and unwrap the promised responses", async () => {
  const original = globalThis.fetch;
  const calls: { path: string; method: string | undefined; body: unknown }[] = [];
  globalThis.fetch = (async (input, init) => {
    const path = String(input);
    calls.push({ path, method: init?.method, body: init?.body ? JSON.parse(String(init.body)) : undefined });
    return new Response(JSON.stringify(path === "/api/jobs" ? { jobs: [{ id: "one" }] } : path.endsWith("/changes") ? { files: [], more: false } : { job: { id: "one" }, chat_title: "Chat", history: [] }), { status: 200 });
  }) as typeof fetch;
  try {
    assert.equal((await api.jobs())[0].id, "one");
    assert.equal((await api.job("one")).history.length, 0);
    assert.deepEqual(await api.changes("one"), { files: [], more: false });
    assert.equal((await api.answerJob("chat", "one", "question", { option: 1 })).id, "one");
    await api.answerJob("chat", "one", "question", { text: "mine" });
    assert.equal((await api.messageJob("chat", "one", "request", "hello")).id, "one");
    await api.sendNewWork("chat", "request", "Fix it");
    assert.deepEqual(calls.pop(), { path: "/api/chats/chat/messages", method: "POST", body: { request_id: "request", text: "Fix it", new_work: true } });
    assert.deepEqual(calls.map((c) => [c.path, c.method, c.body]), [
      ["/api/jobs", "GET", undefined], ["/api/jobs/one", "GET", undefined],
      ["/api/jobs/one/changes", "GET", undefined],
      ["/api/chats/chat/jobs/one/answer", "POST", { question_id: "question", option: 1 }],
      ["/api/chats/chat/jobs/one/answer", "POST", { question_id: "question", text: "mine" }],
      ["/api/chats/chat/jobs/one/messages", "POST", { request_id: "request", text: "hello" }],
    ]);
  } finally { globalThis.fetch = original; }
});


test("fetch failures have a clear message without masking server or other errors", async () => {
  const connection = "Covalent could not be reached. Check your connection and try again.";
  for (const message of ["Failed to fetch", "Load failed", "NetworkError when attempting to fetch resource.", "Network request failed", "fetch failed"]) {
    assert.equal(describe(new TypeError(message)), connection);
  }
  assert.equal(describe(new ApiError("broken", "Failed to fetch", 500)), "Failed to fetch");
  assert.equal(describe(new TypeError("Invalid URL")), "Invalid URL");
  assert.equal(describe(new Error("Load failed")), "Load failed");
  assert.equal(describe(new DOMException("Aborted", "AbortError")), "Aborted");
  const original = globalThis.fetch;
  globalThis.fetch = (async () => { throw new TypeError("Failed to fetch"); }) as typeof fetch;
  try {
    for (const call of [() => api.jobs(), () => api.upload("chat", new File(["x"], "x.txt")), () => api.transcribe(new Blob(["sound"]))]) {
      await assert.rejects(call(), error => { assert.equal(describe(error), connection); return true; });
    }
  } finally { globalThis.fetch = original; }
});

test("steering retries keep an id only for the same message", () => {
  let next = 0;
  const id = () => String(++next);
  const first = steerAttempt(null, "Use less memory", id);
  assert.equal(steerAttempt(first, "Use less memory", id).requestId, first.requestId);
  assert.notEqual(steerAttempt(first, "Look at the disk", id).requestId, first.requestId);
});

test("history is ordered without changing the input and old dates are shown", () => {
  const now = new Date(2025, 4, 3, 12).getTime();
  const yesterday = new Date(2025, 4, 2, 12).getTime();
  const lines = [{ at_ms: now, kind: "ended" as const, text: "done" }, { at_ms: yesterday, kind: "started" as const, text: "start" }];
  assert.deepEqual(orderedHistory(lines).map(line => line.text), ["start", "done"]);
  assert.equal(lines[0].text, "done");
  assert.notEqual(historyTime(yesterday, now), historyTime(now, now));
});

test("patch lines are classified without interpreting markup", () => {
  assert.equal(patchKind("+<b>literal</b>"), "added");
  assert.equal(patchKind("-old"), "removed");
  assert.equal(patchKind("@@ -1 +1 @@"), "context");
});


test("a result suppresses only redundant completion notes", () => {
  for (const text of ["Done.", "All done!", "Task completed.", " finished ", "Same result"]) {
    assert.equal(usefulNote(text, "Same result"), false);
  }
  for (const text of ["Done, but tests failed.", "Not finished.", "Three tests passed."]) {
    assert.equal(usefulNote(text, "Same result"), true);
  }
});
