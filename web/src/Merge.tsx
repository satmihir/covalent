import { useState } from "react";
import { api, describe, type Job } from "./api";
import { mergeable, pullOf } from "./job";

/** Merge merges a job's pull request where the user is reading about it, on a second click. */
export function Merge({ job }: { job: Job }) {
  const pull = pullOf(job);
  const [asked, setAsked] = useState<string | null>(null);
  const [merging, setMerging] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ready = mergeable(job);
  // A refusal is still worth reading once the button it answered has gone.
  if (!pull?.head || (!ready && !merging && !error)) return null;
  // What was asked about is one commit; a newer one is asked about again.
  const confirming = ready && asked === pull.head;

  const merge = async () => {
    setMerging(true);
    setError(null);
    try { await api.mergeJob(job.chat_id, job.id, pull.head!); }
    catch (error) { setError(describe(error)); }
    finally { setMerging(false); setAsked(null); }
  };
  return (
    <div className="job-merge">
      {merging ? <button type="button" className="job-merge-go" disabled>Merging…</button>
        : confirming ? (
          <>
            <span>Merge pull request {pull.number}{pull.base ? ` into ${pull.base}` : ""}?</span>
            <button type="button" className="job-merge-go" autoFocus onClick={() => void merge()}>Yes, merge</button>
            <button type="button" className="job-merge-no" onClick={() => setAsked(null)}>Not now</button>
          </>
        ) : ready && <button type="button" className="job-merge-go" onClick={() => { setError(null); setAsked(pull.head!); }}>Merge</button>}
      {error && <p className="job-error" role="alert">{error}</p>}
    </div>
  );
}
