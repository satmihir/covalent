import { useId, useLayoutEffect, useRef, useState } from "react";
import { api, describe } from "../api";
import type { Job, Question as QuestionData } from "../api";
import { answerSummary, shownQuestion } from "./question";
import "./ask.css";

export function Question({ job, onAnswered }: { job: Job; onAnswered?: (questionId: string) => void }) {
  if (!job.question) return null;
  return <QuestionBody key={job.question.id} job={job} question={job.question} onAnswered={onAnswered} />;
}

function QuestionBody({ job, question, onAnswered }: { job: Job; question: QuestionData; onAnswered?: (questionId: string) => void }) {
  const id = useId();
  const [response, setResponse] = useState<QuestionData | null>(null);
  const [busy, setBusy] = useState(false);
  const sending = useRef(false);
  const [other, setOther] = useState(false);
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const shouldFocusAnswer = useRef(false);
  const answerRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const customRef = useRef<HTMLDivElement>(null);
  const customRequest = useRef(false);
  const visible = shownQuestion(question, response);
  const summary = answerSummary(visible);

  useLayoutEffect(() => {
    if (summary && shouldFocusAnswer.current) {
      answerRef.current?.focus();
      shouldFocusAnswer.current = false;
    }
  }, [summary]);

  useLayoutEffect(() => {
    if (other) inputRef.current?.focus();
  }, [other]);

  // Measure after each edit so wrapping and explicit newlines remain visible on narrow screens.
  useLayoutEffect(() => {
    const field = inputRef.current;
    if (!field) return;
    const fit = () => {
      field.style.height = "auto";
      field.style.height = `${field.scrollHeight + field.offsetHeight - field.clientHeight}px`;
    };
    fit();
    let width = field.clientWidth;
    if (typeof ResizeObserver === "undefined") {
      window.addEventListener("resize", fit);
      return () => window.removeEventListener("resize", fit);
    }
    const observer = new ResizeObserver(() => {
      if (field.clientWidth !== width) { width = field.clientWidth; fit(); }
    });
    observer.observe(field);
    return () => observer.disconnect();
  }, [other, text, visible.state]);

  // The chat's composer sits below its scrollport. Focusing the field alone can leave
  // its send button hidden, especially after an error adds another line above it.
  useLayoutEffect(() => {
    if (!other || (error && !customRequest.current)) return;
    const editor = customRef.current;
    const thread = editor?.closest<HTMLElement>(".thread");
    if (!editor || !thread) return;
    const excess = editor.getBoundingClientRect().bottom - thread.getBoundingClientRect().bottom;
    if (excess > 0) thread.scrollTop += excess + 8;
  }, [other, error]);

  async function answer(value: { option: number } | { text: string }) {
    if (sending.current || question.state !== "open" || ("text" in value && !value.text.trim())) return;
    sending.current = true;
    customRequest.current = "text" in value;
    shouldFocusAnswer.current = true;
    setBusy(true);
    setError(null);
    try {
      const result = await api.answerJob(job.chat_id, job.id, question.id, value);
      if (result.question?.id === question.id) {
        setResponse(result.question);
        if (result.question.state === "answered") onAnswered?.(question.id);
      }
    } catch (err) {
      shouldFocusAnswer.current = false;
      setError(describe(err));
    } finally {
      sending.current = false;
      setBusy(false);
    }
  }

  if (visible.state === "withdrawn") return null;
  if (visible.state === "answered") return summary ? <div ref={answerRef} className="ask-answer" tabIndex={-1} dir="auto">{summary}</div> : null;

  return <div className="ask-question" role="group" aria-labelledby={id}>
    <div className="ask-title" id={id} dir="auto">{visible.text}</div>
    <div className="ask-options">
      {visible.options.map((option, index) => <button className={`ask-option${index === 0 ? " ask-option-primary" : ""}`}
        type="button" key={index} disabled={busy} onClick={() => void answer({ option: index })} dir="auto">
        <span className="ask-label">{option.label}</span>
        {option.cost != null && <span className="ask-cost">{option.cost}</span>}
      </button>)}
      <button type="button" className="ask-other" disabled={busy} onClick={() => { if (other) inputRef.current?.focus(); else setOther(true); }}>Something else</button>
    </div>
    {error && <div className="ask-error" role="alert">{error}</div>}
    {other && <div className="ask-custom" ref={customRef}>
      <label htmlFor={`${id}-answer`}>Your answer</label>
      <textarea ref={inputRef} id={`${id}-answer`} dir="auto" rows={2} value={text} disabled={busy} onChange={event => setText(event.target.value)}
        onKeyDown={event => { if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing && event.nativeEvent.keyCode !== 229) { event.preventDefault(); void answer({ text }); } }} />
      <button type="button" className="ask-send" disabled={busy || !text.trim()} onClick={() => void answer({ text })}>Send answer</button>
    </div>}
  </div>;
}
