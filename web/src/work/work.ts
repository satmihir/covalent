import type { Job } from "../api";
import { waitsForYou } from "../job.ts";

const numbers = ["Nothing", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"];
export function heading(count: number): string {
  return count === 0 ? "Nothing needs you" : `${numbers[count] ?? count} ${count === 1 ? "thing needs" : "things need"} you`;
}

/** groups sorts jobs by what the user can do about them. Each is in one group only. */
export function groups(jobs: readonly Job[]) {
  const asked = (job: Job) => job.question?.state === "open" ? job.question.asked_at_ms : null;
  const newest = (a: Job, b: Job) => (b.ended_at_ms ?? 0) - (a.ended_at_ms ?? 0) || a.id.localeCompare(b.id);
  const rest = jobs.filter(job => !waitsForYou(job));
  const active = (job: Job) => job.state === "working" || job.state === "waiting";
  return {
    // Questions hold work up, so they come first and keep their place by when they were asked.
    waiting: jobs.filter(waitsForYou).sort((a, b) => {
      const x = asked(a), y = asked(b);
      if (x !== null && y !== null) return x - y || a.id.localeCompare(b.id);
      return x !== null ? -1 : y !== null ? 1 : newest(a, b);
    }),
    running: rest.filter(active),
    open: rest.filter(job => !active(job) && job.closed_at_ms == null).sort(newest),
    done: rest.filter(job => !active(job) && job.closed_at_ms != null)
      .sort((a, b) => (b.closed_at_ms ?? 0) - (a.closed_at_ms ?? 0) || a.id.localeCompare(b.id)),
  };
}
