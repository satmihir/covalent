import { useSyncExternalStore } from "react";
import { api, describe, type Job, type ServerEvent } from "../api";
import { listen } from "./events";
import { applyChange, reconcile, type Change, type JobsState } from "./jobsState";
export { needsYou } from "./jobsState";

type View = { jobs: Job[]; loaded: boolean; error: string | null };
let state: JobsState = { jobs: [], archived: new Set() };
let view: View = { jobs: state.jobs, loaded: false, error: null };
const subscribers = new Set<() => void>();
let started = false;
let reading = false;
let queued = false;
let changes: Change[] = [];

function publish(loaded = view.loaded, error = view.error) {
  view = { jobs: state.jobs, loaded, error };
  for (const notify of subscribers) notify();
}

function read() {
  if (reading) { queued = true; return; }
  reading = true;
  changes = [];
  void api.jobs().then(jobs => {
    state = reconcile(jobs, changes);
    publish(true, null);
  }, error => {
    publish(view.loaded, describe(error));
  }).finally(() => {
    reading = false;
    if (queued) { queued = false; read(); }
  });
}

function change(event: Change) {
  if (reading) changes.push(event);
  state = applyChange(state, event);
  publish();
}

function onEvent(event: ServerEvent) {
  if (event.type === "lagged") { read(); return; }
  if (event.type === "job") {
    const unknown = !state.jobs.some(j => j.chat_id === event.job.chat_id) && !state.archived.has(event.job.chat_id);
    change(event);
    if (unknown) read();
  } else if (event.type === "title" || event.type === "archived" || event.type === "deleted") change(event);
}

function start() {
  if (started) return;
  started = true;
  // A read before the first connection opens can miss events too. Reconcile on every open.
  listen({ open: read, event: onEvent });
  read();
}

/** A POST reply may add or update a job without waiting for the event stream. */
export function putJob(job: Job) { change({ type: "job", job }); }

export function useJobs(): View {
  return useSyncExternalStore(notify => {
    subscribers.add(notify);
    start();
    return () => { subscribers.delete(notify); };
  }, () => view, () => view);
}
