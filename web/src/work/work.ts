import type { Job } from "../api";
import { timeDisplay } from "./time.ts";

const numbers = ["Nothing", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine"];
export function heading(count: number): string {
  return count === 0 ? "Nothing needs you" : `${numbers[count] ?? count} ${count === 1 ? "thing needs" : "things need"} you`;
}

/** A single current estimate, never a second assertion about the progress count. */
export function intro(job: Job, now: number): string | null {
  if (job.state !== "working" || !job.left) return null;
  const { words, late } = timeDisplay(job, now);
  if (late) return `${job.title} is taking longer than expected.`;
  if (!words) return null;
  if (words === "Under a minute left") return `${job.title} has under a minute to go.`;
  return `${job.title} has ${words === "About 1 min left" ? "about 1 minute to go" : words.toLowerCase().replace(" min left", " minutes to go")}.`;
}

export function groups(jobs: readonly Job[]) {
  return {
    questions: jobs.filter(job => job.question?.state === "open")
      .sort((a, b) => (a.question?.asked_at_ms ?? 0) - (b.question?.asked_at_ms ?? 0) || a.id.localeCompare(b.id)),
    running: jobs.filter(job => job.state === "working"),
    done: jobs.filter(job => job.state !== "working" && job.state !== "waiting")
      .sort((a, b) => (b.ended_at_ms ?? 0) - (a.ended_at_ms ?? 0) || a.id.localeCompare(b.id)),
  };
}
