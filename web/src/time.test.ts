import { test } from "node:test";
import { strict as assert } from "node:assert";
import { timeDisplay, progressValue } from "./work/time.ts";
import type { Timed } from "./work/time.ts";

const at = 1_000_000;
const job: Timed = { state: "working", done: 3, total: 5, left: { low_ms: 10.4 * 60_000, high_ms: 14.2 * 60_000, at_ms: at, slipped: false } };

test("range counts down and a new estimate replaces a late one", () => {
  assert.deepEqual(timeDisplay(job, at), { words: "About 10 to 15 min left", count: "3 of 5 done", late: false });
  assert.equal(timeDisplay(job, at + 4 * 60_000).words, "About 6 to 11 min left");
  assert.equal(timeDisplay(job, at + 16 * 60_000).late, true);
  const now = at + 16 * 60_000;
  const updated = { ...job, left: { low_ms: 300_000, high_ms: 300_000, at_ms: now, slipped: false } };
  assert.deepEqual(timeDisplay(updated, now + 14_999), { words: "About 5 min left", count: "3 of 5 done", late: false });
  assert.equal(timeDisplay(updated, now + 15_000).words, "About 4 to 5 min left");
  assert.equal(timeDisplay({ ...updated, left: { ...updated.left, low_ms: 20_000, high_ms: 50_000 } }, now).words, "Under a minute left");
  assert.deepEqual(timeDisplay({ ...job, left: null }, now), { words: null, count: "3 of 5 done", late: false });
  assert.equal(timeDisplay({ ...job, left: null, done: null, total: null }, now).words, "Too early to guess");
});

test("late uses actual time, and elapsed cannot be negative", () => {
  const exact = { ...job, left: { low_ms: 60_000, high_ms: 60_000, at_ms: at, slipped: false } };
  assert.equal(timeDisplay(exact, at - 50_000).words, "About 1 min left");
  assert.equal(timeDisplay(exact, at + 60_000).late, false);
  assert.equal(timeDisplay(exact, at + 60_001).late, true);
  assert.equal(timeDisplay({ ...exact, left: { ...exact.left, slipped: true } }, at).late, true);
});

test("progress is bounded and only shown for active counted work", () => {
  assert.deepEqual(progressValue(job), { value: 3, total: 5 });
  assert.deepEqual(progressValue({ ...job, state: "waiting", done: -3 }), { value: 0, total: 5 });
  assert.deepEqual(progressValue({ ...job, done: 7 }), { value: 5, total: 5 });
  for (const input of [{ ...job, state: "finished" }, { ...job, total: 0 }, { ...job, done: null }, { ...job, done: NaN }]) {
    assert.equal(progressValue(input), null);
  }
});
