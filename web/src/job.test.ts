import assert from "node:assert/strict";
import test from "node:test";
import type { Job, Message, Pull } from "./api.ts";
import { checked, elapsed, latest, nowText, outcome, placeJobs, pullText, stateText, withPointer } from "./job.ts";

const MINUTE = 60_000;
const job = (over: Partial<Job> = {}): Job => ({
  id: "j", chat_id: "c", message_id: "reply", session_id: "s", backend: "re:agent", name: "faster-start",
  repo: "me/proj", title: "Make cold starts faster", state: "working", doing: null, done: null, total: null,
  action: null, result: null, evidence: null, note: null, git: null, notice_id: null, has_reply: false,
  started_at_ms: 0, ended_at_ms: null, ...over,
});
const message = (id: string, role: Message["role"]) => ({ id, role }) as Message;

test("time is said to the minute and stops with the job", () => {
  assert.equal(elapsed(job(), 30_000), "under a minute");
  assert.equal(elapsed(job(), 4.9 * MINUTE), "4 min");
  assert.equal(elapsed(job(), 60 * MINUTE), "1 h");
  assert.equal(elapsed(job(), 125 * MINUTE), "2 h 5 min");
  assert.equal(stateText(job(), 30_000), "Working for under a minute");
  assert.equal(stateText(job({ state: "finished", ended_at_ms: 3 * MINUTE }), 99 * MINUTE), "Finished in 3 min");
  assert.equal(stateText(job({ state: "waiting" }), 99 * MINUTE), "Waiting for you");
  // A phone's clock may be behind the server's.
  assert.equal(elapsed(job({ started_at_ms: 5000 }), 0), "under a minute");
});

test("a session that never reports still has something to show", () => {
  assert.equal(nowText(job()), "Getting started");
  assert.equal(nowText(job({ action: "Running cargo test" })), "Running cargo test");
  assert.equal(nowText(job({ action: "Running cargo test", doing: "Timing starts" })), "Timing starts");
  assert.equal(outcome(job({ state: "finished", note: "Tests pass." })), "Tests pass.");
  assert.equal(outcome(job({ state: "finished", note: "Tests pass.", result: "Twice as fast" })), "Twice as fast");
});

test("a job that failed does not show the ending it meant to have", () => {
  const failed = job({ state: "failed", result: "Twice as fast", note: "hit the plan's limit" });
  assert.equal(outcome(failed), "Hit the plan's limit");
  assert.equal(outcome({ ...failed, note: "ended with model_error: no such model" }), "No such model");
  assert.equal(outcome(job({ state: "lost", note: "stopped answering before its task ended" })), "Stopped answering before its task ended. Check its branch before relying on it.");
});

test("checked facts come only from git", () => {
  assert.deepEqual(checked(job()), []);
  assert.deepEqual(checked(job({ git: { branch: "x", commits_ahead_of_default_branch: 1, uncommitted_files: 2, pushed: true } })), ["1 commit", "2 uncommitted files", "pushed"]);
  assert.deepEqual(checked(job({ git: { branch: "x", commits_ahead_of_default_branch: 0, uncommitted_files: 0, pushed: false } })), ["no commits"]);
});

test("a card sits under its reply, and its notice shows only once the chat moved on", () => {
  const ended = job({ state: "finished", notice_id: "n" });
  const thread = [message("ask", "user"), message("reply", "assistant"), message("n", "notice")];
  let placed = placeJobs(thread, [ended]);
  assert.deepEqual(placed.under.get("reply"), [ended]);
  assert.equal(placed.notices.get("n")?.hidden, true);
  placed = placeJobs([...thread.slice(0, 2), message("ask 2", "user"), message("reply 2", "assistant"), message("n", "notice")], [ended]);
  assert.equal(placed.notices.get("n")?.hidden, false);
  placed = placeJobs(thread, [job({ message_id: null }), job({ message_id: "gone" })]);
  assert.equal(placed.loose.length, 2);
});

test("a pointer is shown once for each reply and job", () => {
  const pointer = { message_id: "reply", job_id: "j", title: "Make cold starts faster" };
  const other = { ...pointer, message_id: "later" };
  const shown = [pointer, { ...pointer }, other].reduce(withPointer, []);
  assert.deepEqual(shown, [pointer, other]);
});

test("a pull request whose checks have not started says so", () => {
  const pull = { url: "u", number: 7, title: "t", state: "OPEN", status: "open", head: "a", base: "main", passed: 0, running: 0, failing: [] } as Pull;
  assert.equal(pullText(pull), "Open, no checks yet");
  assert.equal(pullText({ ...pull, passed: 2 }), "Open");
  assert.equal(pullText({ ...pull, state: "MERGED", status: "merged" }), "Merged");
});

test("an event that overtook a snapshot wins over it", () => {
  const ended = job({ state: "finished" });
  assert.deepEqual(latest([job(), job({ id: "k" })], [ended]), [ended, job({ id: "k" })]);
  assert.deepEqual(latest([], [ended]), [ended]);
});
