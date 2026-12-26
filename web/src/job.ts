import type { Job, Message, Pointer, Pull } from "./api";

/** elapsed says how long a job's current step has run, or ran, to the minute. */
export function elapsed(job: Job, nowMs: number): string {
  const minutes = Math.floor(Math.max(0, (job.ended_at_ms ?? nowMs) - (job.since_ms ?? job.started_at_ms)) / 60_000);
  if (minutes < 1) return "under a minute";
  if (minutes < 60) return `${minutes} min`;
  const rest = minutes % 60;
  return `${Math.floor(minutes / 60)} h${rest ? ` ${rest} min` : ""}`;
}

/** stateText names a job's state beside its title. */
export function stateText(job: Job, nowMs: number): string {
  const time = elapsed(job, nowMs);
  switch (job.state) {
    case "working":
      return `Working for ${time}`;
    case "waiting":
      return "Waiting for you";
    case "finished":
      return `Finished in ${time}`;
    case "failed":
      return `Failed after ${time}`;
    case "stopped":
      return `Stopped after ${time}`;
    case "lost":
      return "Lost track of it";
  }
}

/** nowText is what a working job is doing: the session's own words, else its latest tool call. */
export function nowText(job: Job): string {
  return job.doing ?? job.action ?? "Getting started";
}

/** sentence drops the status word before a failure's reason, which the card's state gives. */
function sentence(note: string): string {
  const text = note.replace(/^ended with [a-z_]+: /, "");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

/** outcome is the main line of an ended job. */
export function outcome(job: Job): string {
  switch (job.state) {
    // A turn that failed or was cut short may have reported an ending it never reached.
    case "failed":
      return job.note ? sentence(job.note) : "It ended with an error.";
    case "lost":
      return `${job.note ? sentence(job.note).replace(/\.?$/, ".") : "The session went away."} Check its branch before relying on it.`;
    case "stopped":
      return "You stopped it. What it had done so far is still on its branch.";
    default:
      return job.result ?? job.note ?? "It finished without saying what it did.";
  }
}

/** checked lists what Covalent read in the worktree itself, apart from what the session says. */
export function checked(job: Job): string[] {
  const git = job.git;
  if (!git) return [];
  const commits = git.commits_ahead_of_default_branch;
  const facts: string[] = [];
  if (commits != null) facts.push(commits === 0 ? "no commits" : `${commits} ${commits === 1 ? "commit" : "commits"}`);
  if (git.uncommitted_files) facts.push(`${git.uncommitted_files} uncommitted ${git.uncommitted_files === 1 ? "file" : "files"}`);
  if (git.pushed) facts.push("pushed");
  return facts;
}

/** pullOf is a job's pull request: as last read on GitHub, else as seen when a turn ended. */
export function pullOf(job: Job): Pull | null {
  return job.pull ?? job.git?.pull_request ?? null;
}

/** pullText says how a pull request stands, and pullTone how that should look. */
export function pullText(pull: Pull): string {
  const failing = pull.failing ?? [];
  const passed = pull.passed ?? 0;
  switch (pull.status) {
    case "conflicts": return "Has merge conflicts";
    case "failing": return failing.length === 1 ? `Check failed: ${failing[0]}` : `${failing.length} checks failed`;
    case "running": return `Checks running, ${passed} of ${passed + (pull.running ?? 0)} done`;
    case "draft": return "Draft";
    case "changes": return "Changes requested";
    case "review": return "Waiting for review";
    case "ready": return passed ? "Checks passed, ready to merge" : "Ready to merge";
    case "behind": return "Behind its base branch";
    default:
      if (pull.state === "MERGED") return "Merged";
      if (pull.state === "CLOSED") return "Closed without merging";
      return pull.passed === 0 && !pull.running && !failing.length ? "Open, no checks yet" : "Open";
  }
}

export function pullTone(pull: Pull): "bad" | "good" | "busy" | "quiet" {
  if (pull.status === "conflicts" || pull.status === "failing" || pull.status === "changes") return "bad";
  if (pull.status === "ready" || pull.state === "MERGED") return "good";
  return pull.status === "running" ? "busy" : "quiet";
}

const resting = (job: Job) => job.state !== "working" && job.state !== "waiting" && job.closed_at_ms == null;

/** mergeable says whether a job's pull request can be merged now, with its session at rest. */
export function mergeable(job: Job): boolean {
  return resting(job) && pullOf(job)?.status === "ready";
}

/** waitsForYou says whether a job goes no further without the user: it asks something, or its
 *  pull request is ready or in trouble while its session rests. */
export function waitsForYou(job: Job): boolean {
  if (job.question?.state === "open") return true;
  return resting(job) && ["ready", "failing", "conflicts", "changes"].includes(pullOf(job)?.status ?? "");
}

/** openJobs are those not over yet, the ones that need the user first, then those at work. */
export function openJobs(jobs: Job[]): Job[] {
  const rank = (job: Job) => job.question?.state === "open" ? 0 : job.state === "working" ? 1 : 2;
  return jobs.filter((job) => job.closed_at_ms == null)
    .sort((a, b) => rank(a) - rank(b) || (b.since_ms ?? b.started_at_ms) - (a.since_ms ?? a.started_at_ms));
}

/** latest keeps the newer of two copies of a chat's jobs: a snapshot, and events that arrived
 *  while it was on its way. */
export function latest(snapshot: Job[], events: Iterable<Job>): Job[] {
  let jobs = snapshot;
  for (const job of events) jobs = upsertJob(jobs, job);
  return jobs;
}

export function upsertJob(jobs: Job[], job: Job): Job[] {
  return jobs.some((j) => j.id === job.id) ? jobs.map((j) => (j.id === job.id ? job : j)) : [...jobs, job];
}

/** withPointer adds a pointer to a chat's, once for each reply and job. */
export function withPointer(pointers: Pointer[], pointer: Pointer): Pointer[] {
  const known = pointers.some((p) => p.message_id === pointer.message_id && p.job_id === pointer.job_id);
  return known ? pointers : [...pointers, pointer];
}

/** placeJobs puts each job under the reply that last gave it work; one whose reply is not in the
 *  thread goes at the end. A job's notice says nothing its card does not, so it is only shown,
 *  shortened, when the chat has moved on and the card may be out of sight. */
export function placeJobs(messages: Message[], jobs: Job[]) {
  const at = new Map(messages.map((m, i) => [m.id, i]));
  const under = new Map<string, Job[]>();
  const loose: Job[] = [];
  const notices = new Map<string, { job: Job; hidden: boolean }>();
  for (const job of jobs) {
    const start = job.message_id === null ? undefined : at.get(job.message_id);
    if (job.message_id === null || start === undefined) loose.push(job);
    else under.set(job.message_id, [...(under.get(job.message_id) ?? []), job]);
    // Only the last ending is news; the card has the earlier ones as its steps.
    for (const id of job.notice_ids ?? []) notices.set(id, { job, hidden: true });
    if (job.notice_id === null) continue;
    const end = at.get(job.notice_id);
    const moved = start !== undefined && end !== undefined && messages.slice(start + 1, end).some((m) => m.role !== "notice");
    notices.set(job.notice_id, { job, hidden: !moved });
  }
  return { under, loose, notices };
}
