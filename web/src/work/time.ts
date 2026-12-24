export type Left = { low_ms: number; high_ms: number; at_ms: number; slipped: boolean };
export type Timed = { state: string; done: number | null; total: number | null; left?: Left | null };

/** The display at an instant, independent of the timer that refreshes it. */
export function timeDisplay(job: Timed, nowMs: number): { words: string | null; count: string | null; late: boolean } {
  const count = job.done != null && job.total != null ? `${job.done} of ${job.total} done` : null;
  if (!job.left) return { words: count ? null : "Too early to guess", count, late: false };
  const { low_ms, high_ms, at_ms, slipped } = job.left;
  const elapsed = Math.floor(Math.max(0, nowMs - at_ms) / 15_000) * 15_000;
  const low = Math.max(0, Math.floor((low_ms - elapsed) / 60_000));
  const remainingHigh = high_ms - elapsed;
  const high = Math.ceil(remainingHigh / 60_000);
  const words = remainingHigh < 60_000 ? "Under a minute left"
    : low === high ? `About ${low} min left` : `About ${low} to ${high} min left`;
  return { words, count, late: slipped || nowMs > at_ms + high_ms };
}

/** A valid, clamped progress value, or null if there is no progress to show. */
export function progressValue(job: Timed): { value: number; total: number } | null {
  if ((job.state !== "working" && job.state !== "waiting") || job.done == null || job.total == null ||
      !Number.isFinite(job.done) || !Number.isFinite(job.total) || job.total <= 0) return null;
  return { value: Math.max(0, Math.min(job.done, job.total)), total: job.total };
}
