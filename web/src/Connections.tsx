import { useEffect, useRef, useState } from "react";
import { api, describe, type GoogleConnection } from "./api";

/** Connections is a modal dialog to connect the user's Google account, for every chat. */
export function Connections({ onClose }: { onClose: () => void }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const [google, setGoogle] = useState<GoogleConnection | null>(null);
  // null until the user changes a box: the boxes then show what is connected.
  const [picked, setPicked] = useState<string[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    dialog.current?.showModal();
    const read = () => {
      if (document.visibilityState === "visible") api.connections().then(setGoogle, (e) => setError(describe(e)));
    };
    read();
    // The iPhone app signs in in Safari, so the answer is there when the user comes back.
    document.addEventListener("visibilitychange", read);
    return () => document.removeEventListener("visibilitychange", read);
  }, []);

  const act = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(describe(e));
    } finally {
      setBusy(false);
    }
  };
  const disconnect = () =>
    act(async () => {
      const revoked = await api.disconnectGoogle();
      setPicked(null);
      setGoogle(await api.connections());
      if (!revoked) setError("Covalent forgot the sign-in, but Google did not confirm. Remove Covalent in your Google Account's security settings.");
    });

  const connected = google?.services.filter((s) => s.connected).map((s) => s.alias) ?? [];
  const fresh = google?.state === "disconnected";
  const chosen = picked ?? (fresh ? google.services.map((s) => s.alias) : connected);
  const unchanged = google?.state === "connected" && chosen.length === connected.length && chosen.every((alias) => connected.includes(alias));
  const optIn = google?.services.filter((s) => s.opt_in).map((s) => s.label).join(" and ");

  return (
    <dialog ref={dialog} className="personalization" aria-labelledby="connections-title" onClose={onClose}>
      <h2 id="connections-title">Connections</h2>
      {google && !google.configured && (
        <>
          <p className="personalization-hint">
            To connect a Google account, Covalent needs a Google client of its own. In Google Cloud, create an OAuth client
            of type Web application with this redirect address:
          </p>
          <p><code className="connections-address">{google.redirect}</code></p>
          <p className="personalization-hint">
            Then set <code>COVALENT_GOOGLE_CLIENT_ID</code> and <code>COVALENT_GOOGLE_CLIENT_SECRET</code> where Covalent
            starts, and restart it. The README lists every step.
          </p>
        </>
      )}
      {google?.configured && (
        <>
          <p className="personalization-hint">
            {fresh ? "Let chats read from your Google account." : `Google: ${google.email ?? "connected"}.`} Access is read
            only. Chats read without asking, and what they read goes to the model you are talking to.
          </p>
          {google.state === "expired" && (
            <p className="personalization-error" role="alert">Google ended the sign-in. Reconnect to use it again.</p>
          )}
          <fieldset className="connections-services" disabled={busy}>
            <legend>Chats can read</legend>
            {google.services.map(({ alias, label }) => (
              <label key={alias}>
                <input
                  type="checkbox"
                  checked={chosen.includes(alias)}
                  onChange={(e) => setPicked(e.target.checked ? [...chosen, alias] : chosen.filter((a) => a !== alias))}
                />
                {label}
              </label>
            ))}
          </fieldset>
          <p className="personalization-hint">
            {optIn} starts off in every chat, because anyone can send you mail and a message could try to steer a chat that
            reads it. Turn it on under MCP in the chats that need it. The rest starts on.
          </p>
        </>
      )}
      {error && <p className="personalization-error" role="alert">{error}</p>}
      <div className="personalization-actions">
        {google && google.state !== "disconnected" && (
          <button type="button" className="secondary" disabled={busy} onClick={() => void disconnect()}>
            Disconnect
          </button>
        )}
        <button type="button" className="secondary" onClick={() => dialog.current?.close()}>
          Close
        </button>
        {google?.configured && (
          <button
            type="button"
            className="primary"
            disabled={busy || chosen.length === 0 || unchanged}
            onClick={() => void act(async () => location.assign(await api.connectGoogle(chosen)))}
          >
            {google.state === "disconnected" ? "Connect Google" : google.state === "expired" ? "Reconnect Google" : "Change access"}
          </button>
        )}
      </div>
    </dialog>
  );
}
