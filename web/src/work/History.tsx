import { useState } from "react";
import type { HistoryLine } from "../api";
import { historyTime, orderedHistory } from "./jobParts";
import "./History.css";

const labels: Record<HistoryLine["kind"], string> = {
  started: "Started", step: "You asked", update: "Update", asked: "Asked", answered: "Answered", message: "You said", ended: "Ended",
};

export function History({ lines }: { lines: HistoryLine[] }) {
  const [expanded, setExpanded] = useState(false);
  const ordered = orderedHistory(lines);
  const hidden = Math.max(0, ordered.length - 10);
  const shown = expanded ? ordered : ordered.slice(hidden);
  const now = Date.now();
  return <section className="jobpage-history">
    <h2>History</h2>
    {hidden > 0 && <button type="button" onClick={() => setExpanded(!expanded)}>{expanded ? "Show less" : "Show earlier"}</button>}
    {shown.length ? <ol>{shown.map((line, i) => <li key={`${line.at_ms}-${i}`}>
      <time dateTime={new Date(line.at_ms).toISOString()}>{historyTime(line.at_ms, now)}</time>
      <div><span className={`jobpage-history-kind${line.kind === "update" ? " jobpage-history-update" : ""}`}>{labels[line.kind]}</span><div dir="auto">{line.text}</div></div>
    </li>)}</ol> : <p>No history yet.</p>}
  </section>;
}
