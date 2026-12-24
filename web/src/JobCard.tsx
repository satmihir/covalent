import { useEffect, useState } from "react";
import { api, describe, type Job } from "./api";
import { checked, nowText, outcome, stateText } from "./job";
import { nativeApp } from "./nativeApp";
import { Question } from "./work/Question";
import { Progress, TimeLeft } from "./work/TimeLeft";
import { ChartView } from "./work/ChartView";

type Props = {
  job: Job;
  /** onOpenReply shows the session's full final reply. */
  onOpenReply: (job: Job) => void;
};

/** useNow is the time, kept fresh enough for a clock that shows minutes. */
function useNow(running: boolean): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!running) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 10_000);
    return () => clearInterval(timer);
  }, [running]);
  return now;
}

/** JobCard shows one piece of work a coding session was given, from its start to its ending. */
export function JobCard({ job, onOpenReply }: Props) {
  const working = job.state === "working" || job.state === "waiting";
  const now = useNow(job.state === "working");
  const [answeredId, setAnsweredId] = useState<string | null>(null);
  const needsYou = job.question?.state === "open" && job.question.id !== answeredId;
  const [stopping, setStopping] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const stop = async () => {
    setStopping(true);
    setError(null);
    try {
      // The card changes when the server says the work ended, not when the request returns.
      await api.stopJob(job.chat_id, job.id);
    } catch (error) {
      setError(describe(error));
      setStopping(false);
    }
  };

  const facts = checked(job);
  const pull = job.git?.pull_request;
  // The iPhone app has no tabs to open a live view in, and only re:agent sessions have one.
  const live = !nativeApp && job.repo !== "" && job.backend === "re:agent";
  return (
    <article className={`job ${job.state}`} id={`job-${job.id}`} aria-label={`Job: ${job.title}`}>
      <header>
        <h3>{job.title}</h3>
        <a className="job-work-link" href={`/j/${encodeURIComponent(job.id)}`}>See the work</a>
      </header>
      <div className="job-status-line">
        {(needsYou || job.state !== "working") && <span className={`job-state${needsYou ? " job-needs" : ""}`}>{needsYou ? "Needs you" : job.state === "waiting" && answeredId === job.question?.id ? "Waiting" : stateText(job, now)}</span>}
        {working && <TimeLeft job={job} />}
        {working && (job.state === "working" || job.doing || job.action) && <p className="job-line" dir="auto">{nowText(job)}</p>}
        {job.state === "working" && !needsYou && <span className="job-state">{stateText(job, now)}</span>}
      </div>
      {working ? (
        <div className="job-now">
          {job.doing && job.action && <p className="job-detail" dir="auto">{job.action}</p>}
          <Progress job={job} />
        </div>
      ) : (
        <>
          <p className="job-line">{outcome(job)}</p>
          {job.state === "finished" && job.evidence && <p className="job-detail">{job.evidence}</p>}
        </>
      )}
      {job.charts?.[0] && <div className="job-chart"><ChartView chart={job.charts[0]} size="small" /></div>}
      {job.question && job.question.state !== "withdrawn" && <div className="job-question"><Question job={job} onAnswered={setAnsweredId} /></div>}
      <footer>
        <span className="job-facts" title={working ? undefined : "Covalent checked the branch itself"}>
          {job.repo && `${job.repo}, `}{job.name}{facts.length > 0 && `: ${facts.join(", ")}`}
        </span>
        <span className="job-links">
          {pull && <a href={pull.url} target="_blank" rel="noreferrer">Pull request {pull.number}</a>}
          {live && <a href={`/s/${job.session_id}`} target="_blank" rel="noreferrer">{working ? "Watch live" : "Session"}</a>}
          {job.has_reply && !working && <button type="button" onClick={() => onOpenReply(job)} aria-haspopup="dialog">Full reply</button>}
          {working && <button type="button" className="job-stop" disabled={stopping} onClick={() => void stop()}>{stopping ? "Stopping…" : "Stop"}</button>}
        </span>
      </footer>
      {error && <p className="job-error" role="alert">{error}</p>}
    </article>
  );
}
