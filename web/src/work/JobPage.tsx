import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { CSSProperties } from "react";
import { api, ApiError, describe } from "../api";
import type { HistoryLine, Job } from "../api";
import { checked, nowText, outcome, stateText } from "../job";
import { ChartView } from "./ChartView";
import { Code } from "./Code";
import { History } from "./History";
import { Lists } from "./Lists";
import { Question } from "./Question";
import { Steer } from "./Steer";
import { Progress, TimeLeft } from "./TimeLeft";
import { listen } from "./events";
import { needsYou, putJob, useJobs } from "./jobs";
import { usefulNote } from "./jobParts";
import "./jobpage.css";

export function JobPage({ id }: { id: string }) {
  const [pathId, setPathId] = useState(id);
  useEffect(() => { setPathId(id); }, [id]);
  useEffect(() => {
    const change = () => {
      const match = /^\/j\/([^/]+)$/.exec(location.pathname);
      if (match) setPathId(decodeURIComponent(match[1]));
    };
    window.addEventListener("popstate", change);
    return () => window.removeEventListener("popstate", change);
  }, []);
  return <JobPageBody key={pathId} id={pathId} />;
}

function JobPageBody({ id }: { id: string }) {
  const { jobs } = useJobs();
  const [job, setJob] = useState<Job | null>(null);
  const [history, setHistory] = useState<HistoryLine[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [missing, setMissing] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [stopError, setStopError] = useState<string | null>(null);
  const stopGuard = useRef(false);
  const reload = useRef<() => void>(() => {});
  const side = useRef<HTMLElement>(null);
  const tabs = useRef<HTMLElement>(null);
  const currentTab = useRef<HTMLAnchorElement>(null);
  const [sideHeight, setSideHeight] = useState(90);

  useLayoutEffect(() => {
    const container = tabs.current;
    const current = currentTab.current;
    if (!container || !current) return;
    const bounds = container.getBoundingClientRect();
    const item = current.getBoundingClientRect();
    if (item.left < bounds.left) container.scrollBy({ left: item.left - bounds.left });
    else if (item.right > bounds.right) container.scrollBy({ left: item.right - bounds.right });
  }, [id, !!job]);

  useEffect(() => {
    const element = side.current;
    if (!element) return;
    const measure = () => setSideHeight(element.offsetHeight);
    measure();
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", measure);
      return () => window.removeEventListener("resize", measure);
    }
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [!!job]);

  useEffect(() => {
    let active = true;
    let reading = false;
    let queued = false;
    let version = 0;
    const read = () => {
      if (reading) { queued = true; return; }
      reading = true;
      const before = version;
      void api.job(id).then(data => {
        if (!active) return;
        // An event received during this request is newer than its snapshot.
        if (before === version) setJob({ ...data.job, chat_title: data.chat_title });
        setHistory(data.history);
        setError(null); setMissing(false);
      }, err => {
        if (!active || before !== version) return;
        if (err instanceof ApiError && err.status === 404) setMissing(true);
        else setError(describe(err));
      }).finally(() => {
        reading = false;
        if (active && queued) { queued = false; read(); }
      });
    };
    reload.current = read;
    const unlisten = listen({
      open: read,
      event: event => {
        if (event.type === "lagged" || event.type === "deleted") { read(); return; }
        if (event.type !== "job" || event.job.id !== id) return;
        version++;
        setJob(previous => ({ ...event.job, chat_title: event.job.chat_title ?? previous?.chat_title }));
        setMissing(false); setError(null);
        read();
      },
    });
    if (!reading) read();
    return () => { active = false; unlisten(); reload.current = () => {}; };
  }, [id]);

  async function stop() {
    if (!job || stopGuard.current) return;
    stopGuard.current = true; setStopping(true); setStopError(null);
    try { await api.stopJob(job.chat_id, job.id); reload.current(); }
    catch (err) { setStopError(describe(err)); }
    finally { stopGuard.current = false; setStopping(false); }
  }
  function sent(next: Job) {
    if (next.id !== id) {
      putJob(next);
      window.history.pushState(null, "", `/j/${encodeURIComponent(next.id)}`);
      window.dispatchEvent(new PopStateEvent("popstate"));
    } else reload.current();
  }
  const others = jobs.filter(other => other.id !== id && (other.state === "working" || other.state === "waiting" || needsYou(other)));
  const active = job?.state === "working" || job?.state === "waiting";
  const facts = job ? checked(job) : [];
  return <main className="jobpage">
    <nav ref={tabs} className="jobpage-tabs" aria-label="Work navigation">
      <a className="jobpage-all" href="/work" aria-label="All work">‹ All work</a>
      {job && <a ref={currentTab} className="jobpage-current" href={`/j/${encodeURIComponent(id)}`} aria-current="page"><span dir="auto">{job.title}</span>{needsYou(job) && <span className="jobpage-dot" aria-label="Needs you" />}</a>}
      {others.map(other => <a key={other.id} href={`/j/${encodeURIComponent(other.id)}`}><span dir="auto">{other.title}</span>{needsYou(other) && <span className="jobpage-dot" aria-label="Needs you" />}</a>)}
    </nav>
    {missing ? <div className="jobpage-message"><h1>There is no such job.</h1></div> : !job ? <div className="jobpage-message">
      {error ? <><h1>Job unavailable</h1><p role="alert">{error}</p><button type="button" onClick={() => { setError(null); reload.current(); }}>Retry</button></> : <p role="status">Loading job…</p>}
    </div> : <div className="jobpage-layout" style={{ "--jobpage-footer-height": `${sideHeight}px` } as CSSProperties}>
      <div className="jobpage-main">
        <header className="jobpage-header">
          <div className="jobpage-title-row"><h1 dir="auto" className={job.title.length > 90 ? "jobpage-title-long" : undefined}>{job.title}</h1>
            {active && <div className="jobpage-stop"><button type="button" disabled={stopping} onClick={() => void stop()}>Stop</button></div>}
          </div>
          {stopError && active && <p className="jobpage-stop-error" role="alert">{stopError}</p>}
          <div className="jobpage-status"><strong className={needsYou(job) ? "jobpage-needs" : undefined}>{needsYou(job) ? "Needs you" : stateText(job, Date.now())}</strong> <TimeLeft job={job} /></div>
          {active && <p className="jobpage-doing" dir="auto">{nowText(job)}</p>}
          <Progress job={job} />
        </header>
        {job.question && job.question.state !== "withdrawn" && <div className="jobpage-question"><Question job={job} /></div>}
        {!active && <section className="jobpage-outcome">{job.state === "finished" && <h2>Result</h2>}<p dir="auto">{outcome(job)}</p>
          {job.evidence && job.state === "finished" && <p dir="auto">{job.evidence}</p>}
          {job.note && job.state === "finished" && job.result && usefulNote(job.note, job.result) && <p dir="auto">{job.note}</p>}
          {(job.git?.branch || facts.length > 0) && <p className="jobpage-git" dir="auto">{job.git?.branch ? `Branch ${job.git.branch}${facts.length ? `, ${facts.join(", ")}` : ""}` : facts.join(", ")}</p>}
          {job.git?.pull_request && <p><a href={job.git.pull_request.url} target="_blank" rel="noreferrer">Pull request {job.git.pull_request.number}</a></p>}
        </section>}
        {job.charts?.map((chart, index) => <section className="jobpage-chart" key={`${chart.title}-${index}`}><ChartView chart={chart} size="full" /></section>)}
        <Lists items={job.items} />
        <Code jobId={job.id} />
        <History lines={history} />
        {error && <p role="alert">Could not refresh: {error} <button type="button" onClick={() => reload.current()}>Retry</button></p>}
      </div>
      <aside ref={side} className="jobpage-side" aria-label="Steer this work"><Steer job={job} onSent={sent} /></aside>
    </div>}
  </main>;
}
