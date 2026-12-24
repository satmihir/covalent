import { useEffect, useRef, useState } from "react";
import { api, describe, type Fact } from "./api";

type Props = {
  /** facts is null until they have loaded. */
  facts: Fact[] | null;
  /** onRefresh loads the facts again, and fails when they cannot be read. */
  onRefresh: () => Promise<void>;
  onClose: () => void;
};

/** Memory is a modal dialog to read, edit and delete the facts chats pinned for every chat. */
export function Memory({ facts, onRefresh, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [draft, setDraft] = useState<{ id: string; text: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    dialog.current?.showModal();
    onRefresh().catch((e) => setError(describe(e)));
  }, [onRefresh]);

  const change = async (request: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await request();
      setDraft(null);
      await onRefresh();
    } catch (e) {
      setError(describe(e));
    }
    setBusy(false);
  };

  return (
    <dialog ref={dialog} className="personalization" aria-label="Memory" onClose={onClose}>
      <h2>Memory</h2>
      <p className="personalization-hint">
        Facts saved from your chats. Every chat is told these, including chats already open, with your next message in them.
      </p>
      {error && (
        <p className="personalization-error" role="alert">
          {error}
        </p>
      )}
      {facts?.length === 0 && <p className="memory-empty">Nothing is saved yet. You can ask a chat to remember something.</p>}
      <ul className="memory-facts">
        {facts && [...facts].reverse().map((fact) =>
          draft?.id === fact.id ? (
            <li key={fact.id}>
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  void change(() => api.editFact(fact.id, draft.text));
                }}
              >
                <textarea
                  rows={3}
                  aria-label="Fact"
                  autoFocus
                  disabled={busy}
                  value={draft.text}
                  onChange={(e) => setDraft({ id: fact.id, text: e.target.value })}
                />
                <div className="personalization-actions">
                  <button type="button" disabled={busy} onClick={() => setDraft(null)}>
                    Cancel
                  </button>
                  <button type="submit" className="primary" disabled={busy || !draft.text.trim()}>
                    Save
                  </button>
                </div>
              </form>
            </li>
          ) : (
            <li key={fact.id}>
              <p>{fact.text}</p>
              <div className="memory-foot">
                <time dateTime={new Date(fact.at_ms).toISOString()}>
                  {new Date(fact.at_ms).toLocaleDateString(undefined, { dateStyle: "medium" })}
                </time>
                <button disabled={busy} aria-label={`Edit: ${fact.text}`} onClick={() => setDraft({ id: fact.id, text: fact.text })}>
                  Edit
                </button>
                <button disabled={busy} aria-label={`Delete: ${fact.text}`} onClick={() => void change(() => api.forgetFact(fact.id))}>
                  Delete
                </button>
              </div>
            </li>
          ),
        )}
      </ul>
      <div className="personalization-actions">
        <button type="button" onClick={() => dialog.current?.close()}>
          Close
        </button>
      </div>
    </dialog>
  );
}
