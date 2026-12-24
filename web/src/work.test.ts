import assert from "node:assert/strict";
import test from "node:test";
import type { Job } from "./api.ts";
import { groups, heading, intro } from "./work/work.ts";

const job = (id: string, state: Job["state"], asked?: number, ended?: number) => ({ id, state, ended_at_ms: ended ?? null, question: asked === undefined ? null : { state: "open", asked_at_ms: asked } }) as Job;

test("heading counts in words through nine", () => {
  assert.equal(heading(0), "Nothing needs you");
  assert.equal(heading(1), "One thing needs you");
  assert.equal(heading(9), "Nine things need you");
  assert.equal(heading(10), "10 things need you");
});

test("questions keep their place by asked time and ended work is newest first", () => {
  const jobs = [job("b", "working", 20), job("a", "waiting", 10), job("c", "finished", undefined, 5), job("d", "stopped", undefined, 10)];
  const result = groups(jobs);
  assert.deepEqual(result.questions.map(j => j.id), ["a", "b"]);
  assert.deepEqual(result.running.map(j => j.id), ["b"]);
  assert.deepEqual(result.done.map(j => j.id), ["d", "c"]);
  assert.deepEqual(jobs.map(j => j.id), ["b", "a", "c", "d"]);
});

test("the introduction says only the known estimate and updates when it is late", () => {
  const timed = { ...job("x", "working"), title: "Index work", done: 3, total: 5, left: { low_ms: 600000, high_ms: 900000, at_ms: 0, slipped: false } };
  assert.equal(intro(timed, 0), "Index work has about 10 to 15 minutes to go.");
  assert.equal(intro(timed, 901000), "Index work is taking longer than expected.");
  assert.equal(intro({ ...timed, left: null }, 0), null);
  assert.equal(intro({ ...timed, state: "waiting" }, 0), null);
  assert.equal(intro({ ...timed, left: { ...timed.left, low_ms: 60000, high_ms: 60000 } }, 0), "Index work has about 1 minute to go.");
});
