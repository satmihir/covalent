import { useState, type FormEvent } from "react";
import { api, describe, type Said } from "./api";

type Props = {
  /** query is what to look for, kept by the screen so that deleting a fact can fill it in. */
  query: string;
  onQuery: (query: string) => void;
  onForgotten: (messages: number) => void;
  onOpenChat: (id: string) => void;
};

/** History finds what was said in every chat, and forgets the messages the user picks. */
export function History({ query, onQuery, onForgotten, onOpenChat }: Props) {
  /** results is null until something was searched for. */
  const [results, setResults] = useState<Said[] | null>(null);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [forgotten, setForgotten] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const change = async (request: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await request();
    } catch (e) {
      setError(describe(e));
    }
    setBusy(false);
  };

  const search = (e: FormEvent) => {
    e.preventDefault();
    void change(async () => {
      setResults(await api.searchHistory(query));
      setPicked(new Set());
      setForgotten(0);
    });
  };

  const forget = () =>
    change(async () => {
      await api.forgetMessages([...picked]);
      setResults((list) => list && list.filter((said) => !picked.has(said.id)));
      setForgotten(picked.size);
      onForgotten(picked.size);
      setPicked(new Set());
    });

  const toggle = (id: string) => {
    const next = new Set(picked);
    if (!next.delete(id)) next.add(id);
    setPicked(next);
  };

  return (
    <section className="history" aria-label="Earlier chats">
      <h3>Earlier chats</h3>
      <p className="personalization-hint">
        Chats can search what was said in earlier ones. To have something forgotten, find it here and pick the messages. They stay
        visible in their chat until you delete it.
      </p>
      <form className="history-search" onSubmit={search}>
        <input type="search" aria-label="Search earlier chats" value={query} onChange={(e) => onQuery(e.target.value)} />
        <button type="submit" disabled={busy || !query.trim()}>
          Search
        </button>
      </form>
      {error && (
        <p className="personalization-error" role="alert">
          {error}
        </p>
      )}
      {forgotten > 0 && <p role="status">{forgotten === 1 ? "1 message was forgotten." : `${forgotten} messages were forgotten.`}</p>}
      {results?.length === 0 && forgotten === 0 && <p className="memory-empty">Nothing was found.</p>}
      {results && results.length > 0 && (
        <>
          <ul className="history-results">
            {results.map((said) => (
              <li key={said.id}>
                <label>
                  <input type="checkbox" checked={picked.has(said.id)} disabled={busy} onChange={() => toggle(said.id)} />
                  <span>{said.text}</span>
                </label>
                <div className="memory-foot">
                  <span>
                    {said.speaker === "user" ? "You" : "Covalent"}, {said.date}
                  </span>
                  <button type="button" onClick={() => onOpenChat(said.chat_id)}>
                    {said.chat ?? "Open chat"}
                  </button>
                </div>
              </li>
            ))}
          </ul>
          <div className="personalization-actions">
            <button type="button" className="danger" disabled={busy || picked.size === 0} onClick={() => void forget()}>
              {picked.size === 0 ? "Forget" : `Forget ${picked.size} for good`}
            </button>
          </div>
        </>
      )}
    </section>
  );
}
