import { useEffect, useState } from "react";
import { progressValue, timeDisplay } from "./time";
import type { Timed } from "./time";
import "./time.css";

export function TimeLeft({ job }: { job: Timed }) {
  const [, refresh] = useState(0);
  useEffect(() => {
    if (job.state !== "working" || !job.left) return;
    const timer = setInterval(() => refresh(n => n + 1), 2_000);
    return () => clearInterval(timer);
  }, [job.state, job.left]);
  if (job.state !== "working") return null;
  const { words, count, late } = timeDisplay(job, Date.now());
  return <span className="time-summary">
    {words && <strong>{words}</strong>}
    {late && <span className="time-late">Taking longer than expected</span>}
    {count && <span>{count}</span>}
  </span>;
}

export function Progress({ job }: { job: Timed }) {
  const progress = progressValue(job);
  if (!progress) return null;
  return <div className="time-progress" role="progressbar" aria-label="Job progress"
    aria-valuemin={0} aria-valuemax={progress.total} aria-valuenow={progress.value}>
    <div className="time-progress-fill" style={{ width: `${100 * (progress.value / progress.total)}%` }} />
  </div>;
}
