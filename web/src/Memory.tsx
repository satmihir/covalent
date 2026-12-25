import { useEffect, useRef, useState } from "react";
import { api, describe, type Fact } from "./api";
import { History } from "./History";
import { Notes } from "./Notes";

type Props = {
  /** facts is null until they have loaded. */
  facts: Fact[] | null;
  /** onRefresh loads the facts again, and fails when they cannot be read. */
  onRefresh: () => Promise<void>;
  onOpenChat: (id: string) => void;
  onClose: () => void;
};

/** Memory is a modal dialog to read, edit and delete the facts chats pinned for every chat, and to
 *  forget what was said in earlier ones. */
export function Memory({ facts, onRefresh, onOpenChat, onClose }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [draft, setDraft] = useState<{ id: string; text: string } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [query, setQuery] = useState("");
  /** deleted is the last fact deleted here, which a search may still find where it was said. */
  const [deleted, setDeleted] = useState<string | null>(null);
  /** forgotten counts the messages forgotten since the screen opened. */
  const [forgotten, setForgotten] = useState(0);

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

  const openChat = (id: string) => {
    dialog.current?.close();
    onOpenChat(id);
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
                <button disabled={busy} aria-label={`Delete: ${fact.text}`} onClick={() =>
                    void change(async () => {
                      await api.forgetFact(fact.id);
                      setDeleted(fact.text);
                      setQuery(fact.text);
                    })
                  }>
                  Delete
                </button>
              </div>
            </li>
          ),
        )}
      </ul>
      {deleted && (
        <p className="memory-deleted" role="status">
          Deleted. Chats can still find where you said it: search below to have that forgotten too.
        </p>
      )}
      <Notes forgotten={forgotten} onOpenChat={openChat} />
      <History
        query={query}
        onQuery={setQuery}
        onForgotten={(messages) => setForgotten((before) => before + messages)}
        onOpenChat={openChat}
      />
      <div className="personalization-actions">
        <button type="button" onClick={() => dialog.current?.close()}>
          Close
        </button>
      </div>
    </dialog>
  );
}
