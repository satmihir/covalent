import { useEffect, useState } from "react";
import { api, describe, type Job } from "./api";
import { checked, nowText, outcome, pullOf, pullText, pullTone, stateText } from "./job";
import { Merge } from "./Merge";
import { nativeApp } from "./nativeApp";
import { Question } from "./work/Question";
import { Progress, TimeLeft } from "./work/TimeLeft";
import { ChartView } from "./work/ChartView";
import { Steer } from "./work/Steer";

type Props = {
  job: Job;
  /** onOpenReply shows the session's full final reply. */
  onOpenReply: (job: Job) => void;
  /** away is set where the card is not in its chat: it says which chat, and can be steered. */
  away?: boolean;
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

/** PullLine is a job's pull request and how it stands. */
export function PullLine({ job }: { job: Job }) {
  const pull = pullOf(job);
  if (!pull) return null;
  return (
    <p className={`job-pull ${pullTone(pull)}`}>
      <a href={pull.url} target="_blank" rel="noreferrer">Pull request {pull.number}</a>
      <span className="job-pull-state">{pullText(pull)}</span>
    </p>
  );
}

/** JobCard shows the work a chat gave one coding session, through all its follow-ups. */
export function JobCard({ job, onOpenReply, away }: Props) {
  const working = job.state === "working" || job.state === "waiting";
  const now = useNow(job.state === "working");
  const [answeredId, setAnsweredId] = useState<string | null>(null);
  const needsYou = job.question?.state === "open" && job.question.id !== answeredId;
  const [stopping, setStopping] = useState(false);
  const [dismissing, setDismissing] = useState(false);
  const [steering, setSteering] = useState(false);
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

  // More work after a stop is stopped anew.
  useEffect(() => { if (!working) setStopping(false); }, [working]);

  const dismiss = async () => {
    setDismissing(true);
    setError(null);
    try { await api.dismissJob(job.chat_id, job.id); }
    catch (error) { setError(describe(error)); }
    finally { setDismissing(false); }
  };

  const facts = checked(job);
  const earlier = job.earlier ?? [];
  // The iPhone app has no tabs to open a live view in, and only re:agent sessions have one.
  const live = !nativeApp && job.repo !== "" && job.backend === "re:agent";
  return (
    <article className={`job ${job.state}`} id={away ? undefined : `job-${job.id}`} aria-label={`Job: ${job.title}`}>
      <header>
        <h3 title={away ? job.title : undefined}>{job.title}</h3>
        <a className="job-work-link" href={`/j/${encodeURIComponent(job.id)}`}>See the work</a>
      </header>
      {away && job.chat_title && <p className="job-chat"><a href={`/c/${encodeURIComponent(job.chat_id)}`} aria-label={`Chat: ${job.chat_title}`} dir="auto">{job.chat_title}</a></p>}
      {job.step && <p className="job-step" dir="auto">{job.step}</p>}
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
      <PullLine job={job} />
      <Merge job={job} />
      {earlier.length > 0 && (
        <details className="job-earlier">
          <summary>{earlier.length} earlier {earlier.length === 1 ? "step" : "steps"}</summary>
          <ol>
            {earlier.map((step) => (
              <li key={`${step.at_ms}-${step.ask}`}>
                <span dir="auto">{step.ask}</span>
                {step.outcome && <span className="job-detail" dir="auto">{step.outcome}</span>}
              </li>
            ))}
          </ol>
        </details>
      )}
      <footer>
        <span className="job-facts" title={working ? undefined : "Covalent checked the branch itself"}>
          {job.repo && `${job.repo}, `}{job.name}{facts.length > 0 && `: ${facts.join(", ")}`}
        </span>
        <span className="job-links">
          {away && <button type="button" aria-expanded={steering} onClick={() => setSteering(!steering)}>{working ? "Steer" : "Ask for more"}</button>}
          {live && <a href={`/s/${job.session_id}`} target="_blank" rel="noreferrer">{working ? "Watch live" : "Session"}</a>}
          {job.has_reply && !working && <button type="button" onClick={() => onOpenReply(job)} aria-haspopup="dialog">Full reply</button>}
          {!working && job.closed_at_ms === null && <button type="button" disabled={dismissing} onClick={() => void dismiss()}>Dismiss</button>}
          {working && <button type="button" className="job-stop" disabled={stopping} onClick={() => void stop()}>{stopping ? "Stopping…" : "Stop"}</button>}
        </span>
      </footer>
      {away && steering && <div className="job-steer"><Steer job={job} onSent={() => {}} /></div>}
      {error && <p className="job-error" role="alert">{error}</p>}
    </article>
  );
}
