import { useEffect, useState } from "react";
import { api, describe, type Noted } from "./api";

type Props = {
  /** forgotten counts the messages forgotten elsewhere on the screen, which can take notes along. */
  forgotten: number;
  onOpenChat: (id: string) => void;
};

/** Notes lists by topic what was noted from earlier chats, with the messages behind each note, and
 *  shows nothing while there are none. */
export function Notes({ forgotten, onOpenChat }: Props) {
  const [notes, setNotes] = useState<Noted[]>([]);
  /** opened is the note whose messages are shown. */
  const [opened, setOpened] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = () => api.notes().then(setNotes);
  useEffect(() => {
    load().catch((e) => setError(describe(e)));
  }, [forgotten]);

  const change = async (request: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await request();
      await load();
    } catch (e) {
      setError(describe(e));
    }
    setBusy(false);
  };

  const topics = [...new Set(notes.map((note) => note.topic))];
  if (notes.length === 0 && !error) return null;
  return (
    <section className="notes" aria-label="Notes">
      <h3>Notes</h3>
      <p className="personalization-hint">Taken from your chats once they go quiet. This is a trial: no chat uses them yet.</p>
      {error && (
        <p className="personalization-error" role="alert">
          {error}
        </p>
      )}
      {topics.map((topic) => {
        const about = notes.filter((note) => note.topic === topic);
        return (
          <details key={topic}>
            <summary>
              {topic} <span>{about.length}</span>
            </summary>
            <ul className="memory-facts">
              {about.map((note) => (
                <li key={note.id}>
                  <p>{note.text}</p>
                  <div className="memory-foot">
                    <span>{note.date}</span>
                    <button aria-expanded={opened === note.id} onClick={() => setOpened(opened === note.id ? null : note.id)}>
                      {note.said.length === 1 ? "1 message" : `${note.said.length} messages`}
                    </button>
                    <button disabled={busy} aria-label={`Wrong: ${note.text}`} onClick={() => void change(() => api.removeNote(note.id))}>
                      Wrong
                    </button>
                  </div>
                  {opened === note.id && (
                    <div className="note-messages">
                      {note.said.map((said) => (
                        <div key={said.id}>
                          <p>{said.text}</p>
                          <div className="memory-foot">
                            <span>
                              {said.speaker === "user" ? "You" : "Covalent"}, {said.date}
                            </span>
                            <button onClick={() => onOpenChat(said.chat_id)}>{said.chat ?? "Open chat"}</button>
                          </div>
                        </div>
                      ))}
                      <div className="personalization-actions">
                        <button
                          className="danger"
                          disabled={busy}
                          onClick={() => void change(() => api.forgetMessages(note.said.map((said) => said.id)))}
                        >
                          {note.said.length === 1 ? "Forget this message for good" : `Forget these ${note.said.length} messages for good`}
                        </button>
                      </div>
                    </div>
                  )}
                </li>
              ))}
            </ul>
          </details>
        );
      })}
    </section>
  );
}
