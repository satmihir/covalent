import assert from "node:assert/strict";
import test from "node:test";
import type { Job } from "./api.ts";
import { groups, heading } from "./work/work.ts";

const job = (id: string, state: Job["state"], asked?: number, ended?: number) => ({ id, state, ended_at_ms: ended ?? null, question: asked === undefined ? null : { state: "open", asked_at_ms: asked } }) as Job;

test("heading counts in words through nine", () => {
  assert.equal(heading(0), "Nothing needs you");
  assert.equal(heading(1), "One thing needs you");
  assert.equal(heading(9), "Nine things need you");
  assert.equal(heading(10), "10 things need you");
});

test("each job is in one group: what waits for the user, what runs, what is open and what is done", () => {
  const pull = (id: string, status: string, over: Partial<Job> = {}) => ({ ...job(id, "finished", undefined, 30), closed_at_ms: null, pull: { url: "u", number: 1, state: "OPEN", status }, ...over }) as Job;
  const jobs = [
    pull("ready", "ready"), pull("running-checks", "running"), pull("fixing", "failing", { state: "working", ended_at_ms: null }), pull("put away", "failing", { closed_at_ms: 7 }),
    job("b", "working", 20), job("a", "waiting", 10), job("busy", "working"),
    { ...job("c", "finished", undefined, 5), closed_at_ms: 40 }, job("d", "stopped", undefined, 10),
  ];
  const ids = (list: Job[]) => list.map(j => j.id);
  const result = groups(jobs);
  assert.deepEqual(ids(result.waiting), ["a", "b", "ready"]);
  assert.deepEqual(ids(result.running), ["fixing", "busy"]);
  assert.deepEqual(ids(result.open), ["running-checks", "d"]);
  assert.deepEqual(ids(result.done), ["c", "put away"]);
});
