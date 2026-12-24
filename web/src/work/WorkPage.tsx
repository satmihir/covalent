import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, describe } from "../api";
import { trimConversationText } from "../confirmation";
import { ArrowUpIcon, Logo } from "../icons";
import { Reach } from "../Reach";
import { nowText, outcome } from "../job";
import { ChartView } from "./ChartView";
import { Dictate, joined } from "./Dictate";
import { useJobs } from "./jobs";
import { Nav } from "./Nav";
import { navigate } from "./navigate";
import { Question } from "./Question";
import { Progress, TimeLeft } from "./TimeLeft";
import { groups, heading, intro } from "./work";
import "./work.css";

// The route unmounts while viewing a job; keep the reader's place when they return.
let workScrollTop = 0;

export function WorkPage() {
  const { jobs, loaded, error } = useJobs();
  const scroller = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = scroller.current;
    if (!loaded || !element) return;
    element.scrollTop = workScrollTop;
    return () => { workScrollTop = element.scrollTop; };
  }, [loaded]);
  const { questions, running, done } = groups(jobs);
  const knownTime = running.length === 1 && running[0].left ? running[0] : null;
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    if (!knownTime) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 2_000);
    return () => window.clearInterval(timer);
  }, [knownTime?.id, knownTime?.left]);
  const sentence = knownTime ? intro(knownTime, now) : null;
  const [draft, setDraft] = useState("");
  const [sending, setSending] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [dictating, setDictating] = useState(false);
  const field = useRef<HTMLInputElement>(null);
  const busy = useRef(false);
  const attempt = useRef<{ text: string; requestId: string; chatId: string | null } | null>(null);

  async function send() {
    const text = trimConversationText(draft);
    if (!text || busy.current || dictating) return;
    busy.current = true;
    setSending(true);
    setSendError(null);
    if (!attempt.current || attempt.current.text !== text) attempt.current = { text, requestId: crypto.randomUUID(), chatId: attempt.current?.chatId ?? null };
    const current = attempt.current;
    try {
      if (!current.chatId) {
        // A new chat uses the viewer's remembered choice, or the server default.
        let model: string | null = null, effort: string | null = null;
        try {
          model = localStorage.getItem("covalent.model");
          if (model) effort = localStorage.getItem("covalent.effort");
        } catch { /* Storage is optional, just as on the chat page. */ }
        if (model) {
          try {
            const catalog = await api.models();
            const offered = catalog.models.find(item => item.id === model);
            if (!offered) { model = null; effort = null; }
            else if (effort === null || !offered.efforts.includes(effort)) effort = offered.effort;
          } catch { /* The chat page also keeps the remembered choice if the catalog is unavailable. */ }
        }
        current.chatId = (await api.create(model, effort)).id;
      }
      await api.send(current.chatId, current.requestId, current.text);
      setDraft("");
      setSending(false);
      busy.current = false;
      attempt.current = null;
      navigate(`/c/${encodeURIComponent(current.chatId)}`);
    } catch (reason) {
      setSendError(`Could not send: ${describe(reason)}`);
      busy.current = false;
      setSending(false);
    }
  }

  return <main className="work-page">
    <header className="work-header"><a className="work-brand" href="/" aria-label="Covalent home"><Logo size={26} /><span>Covalent</span></a><Nav current="work" /></header>
    <div className="work-scroll" role="region" aria-label="Work overview" tabIndex={0} ref={scroller}>
    {!loaded ? error ? <div className="work-status" role="alert">Could not load work: {error} <button type="button" onClick={() => window.location.reload()}>Retry</button></div> : <p className="work-status">Loading work…</p> : <>
      {error && <p role="alert">Could not refresh work: {error} <button type="button" onClick={() => window.location.reload()}>Retry</button></p>}
      <div className="work-layout">
        <div className="work-main">
          <h1>{heading(questions.length)}</h1>
          {sentence && <p className="work-intro" dir="auto">{sentence}</p>}
          {jobs.length === 0 && <p className="work-intro">Jobs you start in chat will appear here. <a href="/">Go to chat</a></p>}
          <div className="work-questions">{questions.map(job => <article className="work-question-card" key={job.id}>
            <div className="work-question-content">
              <div className="work-card-header"><span className="work-card-title" dir="auto" title={job.title}>{job.title}</span><a href={`/j/${encodeURIComponent(job.id)}`}>See the work</a></div>
              <Question job={job} />
            </div>
            {job.charts?.[0] && <div className="work-card-chart"><div dir="auto">{job.charts[0].title}</div><ChartView chart={job.charts[0]} size="small" /></div>}
          </article>)}</div>
        </div>
        <aside className="work-aside">
          <section aria-labelledby="work-running"><h2 id="work-running">Running now</h2>
            {running.length === 0 && <p className="work-empty">No jobs running.</p>}
            {running.map(job => <div className="work-row" key={job.id}>
              <a className="work-job-link" href={`/j/${encodeURIComponent(job.id)}`} dir="auto">{job.title}</a>
              <div className="work-detail" dir="auto">{nowText(job)}</div><TimeLeft job={job} /><Progress job={job} />
            </div>)}
          </section>
          <section aria-labelledby="work-done"><h2 id="work-done">Done</h2>
            {done.length === 0 && <p className="work-empty">No finished jobs yet.</p>}
            {done.map(job => <div className="work-row" key={job.id}>
              <a className="work-job-link" href={`/j/${encodeURIComponent(job.id)}`} dir="auto">{job.title}</a>
              {job.state !== "finished" && <div className="work-ended">{job.state === "stopped" ? "Stopped" : job.state === "failed" ? "Failed" : "Lost"}</div>}
              <div className="work-detail" dir="auto">{outcome(job)}</div>
            </div>)}
          </section>
        </aside>
      </div>
    </>}
    <div className="work-below"><div className="work-reach"><Reach /></div></div>
    </div>
    <div className="work-compose-dock"><form className="work-compose" onSubmit={event => { event.preventDefault(); void send(); }}>
      {sendError && <p className="work-compose-error" role="alert">{sendError}</p>}
      <div className="work-compose-field">
        <input ref={field} aria-label="What else needs doing?" placeholder="What else needs doing?" dir="auto" value={draft} disabled={sending} onChange={event => setDraft(event.target.value)} />
        <Dictate disabled={sending} onText={words => { setDraft(now => joined(now, words)); field.current?.focus(); }} onError={setSendError} onActive={setDictating} />
        <button type="submit" aria-label="Send" disabled={sending || dictating || !trimConversationText(draft)}><ArrowUpIcon /></button>
      </div>
    </form></div>
  </main>;
}
