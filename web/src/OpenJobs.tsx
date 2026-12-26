import { useEffect, useState } from "react";
import type { Job, Message } from "./api";
import { nowText, openJobs, outcome, pullOf, pullText, pullTone, stateText } from "./job";

const FEW = 2;

/** useOutOfSight tells which cards are in the chat but not on the screen. */
function useOutOfSight(jobs: Job[], messages: Message[]): Set<string> {
  const [away, setAway] = useState<Set<string>>(new Set());
  const ids = jobs.map((job) => `${job.id}:${job.message_id}`).join(" ");
  useEffect(() => {
    if (typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver((entries) => setAway((before) => {
      const next = new Set(before);
      for (const entry of entries) {
        const id = entry.target.id.slice("job-".length);
        if (entry.isIntersecting) next.delete(id);
        else next.add(id);
      }
      return next;
    }));
    for (const job of jobs) {
      const card = document.getElementById(`job-${job.id}`);
      if (card) observer.observe(card);
    }
    return () => observer.disconnect();
  // A card that moves under another reply is a new element, and so may be one whose reply came.
  }, [ids, messages.length]);
  return away;
}

function status(job: Job): { text: string; tone: string } {
  if (job.question?.state === "open") return { text: "Needs you", tone: "needs" };
  if (job.state === "working") return { text: nowText(job), tone: "busy" };
  if (job.state === "failed" || job.state === "lost") return { text: stateText(job, Date.now()), tone: "bad" };
  const pull = pullOf(job);
  if (pull) return { text: `PR ${pull.number}: ${pullText(pull)}`, tone: pullTone(pull) };
  return { text: outcome(job), tone: "quiet" };
}

/** OpenJobs keeps the work that is not over yet within reach while its card is out of sight. */
export function OpenJobs({ jobs, messages }: { jobs: Job[]; messages: Message[] }) {
  const open = openJobs(jobs);
  const away = useOutOfSight(open, messages);
  const [all, setAll] = useState(false);
  const hidden = open.filter((job) => away.has(job.id));
  if (hidden.length === 0) return null;
  const shown = all ? hidden : hidden.slice(0, FEW);
  const show = (job: Job) => document.getElementById(`job-${job.id}`)?.scrollIntoView({ block: "center" });
  return (
    <div className="open-jobs" role="group" aria-label="Open jobs">
      {shown.map((job) => {
        const { text, tone } = status(job);
        return (
          <button key={job.id} type="button" className={`open-job ${tone}`} onClick={() => show(job)}>
            <span className="open-job-title" dir="auto">{job.title}</span>
            <span className="open-job-state" dir="auto">{text}</span>
          </button>
        );
      })}
      {hidden.length > FEW && (
        <button type="button" className="open-jobs-more" aria-expanded={all} onClick={() => setAll(!all)}>
          {all ? "Show fewer" : `${hidden.length - FEW} more`}
        </button>
      )}
    </div>
  );
}
