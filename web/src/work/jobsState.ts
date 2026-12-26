import type { Job, ServerEvent } from "../api";

export type Change = Extract<ServerEvent, { type: "job" | "title" | "archived" | "deleted" }>;
/** archived holds the chats put away meanwhile. Their jobs stay out of sight, but for those that
 *  the server still lists, as another chat gave them more to do. */
export type JobsState = { jobs: Job[]; archived: ReadonlySet<string> };

/** Apply ordered events over either the current state or a snapshot being reconciled. */
export function applyChange(state: JobsState, change: Change): JobsState {
  if (change.type === "archived" || change.type === "deleted") {
    return { jobs: state.jobs.filter(j => j.chat_id !== change.chat_id), archived: new Set([...state.archived, change.chat_id]) };
  }
  if (change.type === "title") {
    return { ...state, jobs: state.jobs.map(j => j.chat_id === change.chat_id ? { ...j, chat_title: change.title } : j) };
  }
  const job = change.job;
  if (state.archived.has(job.chat_id) && !state.jobs.some(j => j.id === job.id)) return state;
  const known = state.jobs.find(j => j.id === job.id) ?? state.jobs.find(j => j.chat_id === job.chat_id);
  const merged = job.chat_title === undefined && known ? { ...job, chat_title: known.chat_title } : job;
  const exists = state.jobs.some(j => j.id === job.id);
  return { ...state, jobs: exists ? state.jobs.map(j => j.id === job.id ? merged : j) : [...state.jobs, merged] };
}

export function reconcile(snapshot: Job[], changes: readonly Change[], archived: ReadonlySet<string> = new Set()): JobsState {
  return changes.reduce(applyChange, { jobs: snapshot, archived } as JobsState);
}

export function needsYou(job: Job): boolean { return job.question?.state === "open"; }
