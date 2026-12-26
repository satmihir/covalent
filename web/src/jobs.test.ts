import assert from "node:assert/strict";
import test from "node:test";
import type { Job } from "./api.ts";
import { applyChange, needsYou, reconcile } from "./work/jobsState.ts";
import { listen } from "./work/events.ts";

const job = (over: Partial<Job> = {}) => ({ id: "j", chat_id: "c", title: "Work", ...over }) as Job;

test("replay events over an older snapshot, retaining and changing chat titles", () => {
  const old = job({ chat_title: "Before", doing: "Old" });
  const state = reconcile([old], [
    { type: "job", job: job({ doing: "New" }) },
    { type: "title", chat_id: "c", title: "After" },
    { type: "job", job: job({ id: "j2" }) },
  ]);
  assert.deepEqual(state.jobs.map(j => j.chat_title), ["After", "After"]);
  assert.equal(state.jobs[0].doing, "New");
  const archived = applyChange(state, { type: "archived", chat_id: "c" });
  assert.equal(archived.jobs.length, 0);
  assert.equal(applyChange(state, { type: "deleted", chat_id: "c" }).jobs.length, 0);
  assert.equal(applyChange(archived, { type: "job", job: old }).jobs.length, 0);
});

test("a job the server still lists after its chat was archived is followed on", () => {
  const archived = applyChange(reconcile([job()], []), { type: "archived", chat_id: "c" });
  const read = reconcile([job()], [], archived.archived);
  const change = (id: string) => applyChange(read, { type: "job", job: job({ id, doing: "New" }) }).jobs;
  assert.deepEqual(change("j").map(j => j.doing), ["New"]);
  assert.deepEqual(change("other").map(j => j.id), ["j"]);
});

test("only open questions need the owner", () => {
  assert.equal(needsYou(job()), false);
  assert.equal(needsYou(job({ question: { state: "open" } as NonNullable<Job["question"]> })), true);
  assert.equal(needsYou(job({ question: { state: "answered" } as NonNullable<Job["question"]> })), false);
});

test("listeners share one stream and late subscribers hear open", () => {
  const original = globalThis.EventSource;
  class Fake {
    static instances: Fake[] = [];
    onopen: (() => void) | null = null;
    onerror: (() => void) | null = null;
    onmessage: ((event: { data: string }) => void) | null = null;
    closed = false;
    url: string;
    constructor(url: string) { this.url = url; Fake.instances.push(this); }
    close() { this.closed = true; }
  }
  globalThis.EventSource = Fake as unknown as typeof EventSource;
  try {
    const seen: string[] = [];
    const off1 = listen({ open: () => seen.push("open1"), event: e => seen.push(e.type), error: () => seen.push("error") });
    const stream = Fake.instances[0];
    assert.equal(stream.url, "/api/events");
    stream.onopen?.();
    const off2 = listen({ open: () => seen.push("open2"), event: e => seen.push(e.type) });
    assert.equal(Fake.instances.length, 1);
    stream.onmessage?.({ data: '{"type":"lagged"}' });
    stream.onerror?.();
    assert.deepEqual(seen, ["open1", "open2", "lagged", "lagged", "error"]);
    off1(); assert.equal(stream.closed, false);
    off2(); assert.equal(stream.closed, true);
  } finally { globalThis.EventSource = original; }
});
