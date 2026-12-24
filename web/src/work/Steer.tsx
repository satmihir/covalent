import { useLayoutEffect, useRef, useState } from "react";
import { api, describe } from "../api";
import type { Job } from "../api";
import { Dictate, joined } from "./Dictate";
import { steerAttempt } from "./jobParts";
import type { SteerAttempt } from "./jobParts";
import "./Steer.css";

export function Steer({ job, onSent }: { job: Job; onSent: (job: Job) => void }) {
  return <SteerBody key={`${job.chat_id}/${job.id}`} job={job} onSent={onSent} />;
}

function SteerBody({ job, onSent }: { job: Job; onSent: (job: Job) => void }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [sent, setSent] = useState(false);
  const [dictating, setDictating] = useState(false);
  const sending = useRef(false);
  const attempt = useRef<SteerAttempt | null>(null);
  const field = useRef<HTMLTextAreaElement>(null);

  useLayoutEffect(() => {
    const el = field.current;
    if (!el) return;
    const fit = () => { el.style.height = "auto"; el.style.height = `${el.scrollHeight}px`; };
    fit();
    let width = el.clientWidth;
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      if (el.clientWidth !== width) { width = el.clientWidth; fit(); }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [text]);

  async function send() {
    if (sending.current || dictating || !text.trim()) return;
    sending.current = true;
    const current = steerAttempt(attempt.current, text, () => crypto.randomUUID());
    attempt.current = current;
    setBusy(true); setError(null); setSent(false);
    try {
      const result = await api.messageJob(job.chat_id, job.id, current.requestId, current.text);
      attempt.current = null;
      setText(""); setSent(true);
      onSent(result);
    } catch (err) {
      setError(describe(err));
    } finally {
      sending.current = false; setBusy(false);
    }
  }
  return <div className="jobpage-steer">
    <div className="jobpage-steer-field">
      <textarea ref={field} aria-label="Steer it, or ask why" placeholder="Steer it, or ask why" dir="auto" rows={1} value={text} readOnly={busy} aria-busy={busy}
        onChange={e => { setText(e.target.value); setSent(false); }}
        onKeyDown={e => { if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); void send(); } }} />
      <Dictate disabled={busy} onText={words => { setText(now => joined(now, words)); setSent(false); field.current?.focus(); }} onError={setError} onActive={setDictating} />
      <button type="button" className="jobpage-steer-send" disabled={busy || dictating || !text.trim()} onClick={() => void send()}>Send</button>
    </div>
    {error && <div className="jobpage-steer-error" role="alert">{error}</div>}
    {sent && <div className="jobpage-steer-sent" role="status">Passed on.</div>}
  </div>;
}
