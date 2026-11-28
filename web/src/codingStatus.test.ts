// @ts-nocheck — node:test is provided by Node's test runner, not the web build.
import assert from "node:assert/strict";
import test from "node:test";
import { codingDots, codingReads, codingStatusRefresh } from "./codingStatus.ts";

function browserStorage() {
  const values = new Map();
  return () => ({ getItem: (key) => values.get(key), setItem: (key, value) => values.set(key, value) });
}

const chat = (active, ...reply_ids) => ({ active, reply_ids });

test("active becomes unread on completion and clears only with a read receipt", () => {
  const reads = codingReads(browserStorage());
  const dot = (status) => codingDots({ chat: status }, reads.has).get("chat");
  assert.equal(dot(chat(true)), "active");
  const completed = chat(false, "notice-1");
  assert.equal(dot(completed), "unread");
  // Repeated snapshots (including ones fetched by an already open chat) aren't read receipts.
  assert.equal(dot(completed), "unread");
  reads.record("notice-1");
  assert.equal(dot(completed), undefined);
});

test("active wins over unread; opening one reply does not read a different linked reply", () => {
  const reads = codingReads(browserStorage());
  const dots = (active) => codingDots({ chat: chat(active, "session-a-turn-1", "session-b-turn-1"), other: chat(false) }, reads.has);
  assert.deepEqual([...dots(true)], [["chat", "active"]]);
  reads.record("session-a-turn-1");
  assert.equal(dots(true).get("chat"), "active");
  assert.equal(dots(false).get("chat"), "unread");
  reads.record("session-b-turn-1");
  assert.equal(dots(false).size, 0);
});

test("a reload or reconnect preserves read and unread IDs across successive turns", () => {
  const storage = browserStorage();
  codingReads(storage).record("turn-1");
  const reloaded = codingReads(storage);
  const dot = (...ids) => codingDots({ chat: chat(false, ...ids) }, reloaded.has).get("chat");
  assert.equal(dot("turn-1"), undefined);
  assert.equal(dot("turn-1", "turn-2"), "unread");
  // A second tab may view turn 2 independently; it doesn't overwrite turn 1.
  codingReads(storage).record("turn-2");
  assert.equal(dot("turn-1", "turn-2"), undefined);
  assert.equal(dot("turn-1", "turn-2", "turn-3"), "unread");
});

test("a completion during an in-flight snapshot causes a fresh load without applying stale status", async () => {
  const pending = [];
  const shown = [];
  const refresh = codingStatusRefresh(() => new Promise((resolve) => pending.push(resolve)), (status) => shown.push(status));
  const first = refresh();
  await refresh();
  await refresh();
  assert.equal(pending.length, 1);
  pending.shift()({ chat: chat(true) });
  await new Promise(setImmediate);
  assert.deepEqual(shown, []);
  assert.equal(pending.length, 1);
  const finished = { chat: chat(false, "reply") };
  pending.shift()(finished);
  await first;
  assert.deepEqual(shown, [finished]);
});
