import { useEffect, useRef, useState } from "react";
import { api, describe } from "../api";
import type { Changes } from "../api";
import { patchKind } from "./jobParts";
import "./Code.css";

export function Code({ jobId }: { jobId: string }) {
  return <CodeBody key={jobId} jobId={jobId} />;
}

function CodeBody({ jobId }: { jobId: string }) {
  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [changes, setChanges] = useState<Changes | null>(null);
  const [error, setError] = useState<string | null>(null);
  const generation = useRef(0);
  useEffect(() => () => { generation.current++; }, []);

  async function load() {
    const current = ++generation.current;
    setLoading(true); setError(null); setChanges(null);
    try {
      const result = await api.changes(jobId);
      if (current === generation.current) setChanges(result);
    } catch (err) {
      if (current === generation.current) setError(describe(err));
    } finally {
      if (current === generation.current) setLoading(false);
    }
  }
  function toggle() {
    if (open) { generation.current++; setOpen(false); }
    else { setOpen(true); void load(); }
  }
  return <section className="jobpage-code">
    <button type="button" className="jobpage-code-toggle" onClick={toggle} aria-expanded={open}>{open ? "Hide code" : "Show code"}</button>
    {open && <div className="jobpage-code-content">
      {loading && <p role="status">Loading changes…</p>}
      {error && <div role="alert">{error} <button type="button" onClick={() => void load()}>Retry</button></div>}
      {changes && <>
        {changes.files.length === 0 && <p>No changes to show.</p>}
        {changes.files.map((file, index) => <article className="jobpage-file" key={`${file.path}-${index}`}>
          <div className="jobpage-file-heading"><strong dir="auto">{file.path}</strong><span>+{file.added} −{file.removed}</span></div>
          {file.patch == null ? <p>Patch was cut or is binary.</p> : <pre className="jobpage-patch" tabIndex={0} aria-label={`Patch for ${file.path}`}><code>{file.patch.split("\n").map((line, i, lines) => <span key={i} className={`jobpage-patch-${patchKind(line)}`}>{line}{i < lines.length - 1 ? "\n" : ""}</span>)}</code></pre>}
        </article>)}
        {changes.more && <p>More files are not shown.</p>}
      </>}
    </div>}
  </section>;
}
