import { useEffect, useState } from "react";
import { describe } from "./api";
import { nativeNotifications, type PhoneState } from "./nativeApp";
import { savePhone, testPhone, type PushSettings } from "./push";

/** PhoneReach turns notifications on and tries them inside the iPhone app. */
export function PhoneReach({ settings }: { settings: PushSettings }) {
  const [phone, setPhone] = useState<PhoneState | null>(null);
  const [busy, setBusy] = useState(false);
  const [sent, setSent] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const sync = async (ask: boolean) => {
    setError(null);
    try {
      const state = await nativeNotifications!.postMessage(ask ? "ask" : "state");
      await savePhone(state);
      setPhone(state);
    } catch (reason) {
      setPhone(current => current ?? { state: "off" });
      setError(`Could not turn on notifications: ${describe(reason)}`);
    }
  };
  useEffect(() => {
    void sync(false);
    // The user may come back from iOS's settings, having changed the answer there.
    const back = () => { if (document.visibilityState === "visible") void sync(false); };
    document.addEventListener("visibilitychange", back);
    return () => document.removeEventListener("visibilitychange", back);
  }, []);

  const turnOn = async () => { setBusy(true); await sync(true); setBusy(false); };
  const tryIt = async () => {
    setBusy(true); setSent(false); setError(null);
    try { await testPhone(phone!); setSent(true); }
    catch (reason) { setError(`Could not send a test: ${describe(reason)}`); }
    finally { setBusy(false); }
  };
  if (!phone) return null;
  return <>
    {phone.state === "denied" ? <p className="reach-status">Notifications are off for Covalent. Turn them on in the iPhone's Settings, under Covalent.</p>
      : phone.state === "off" ? <button type="button" className="reach-enable" disabled={busy} onClick={() => void turnOn()}>Turn on notifications</button>
      : !settings.phone ? <p className="reach-status">This iPhone is ready, but Covalent has no Apple push key yet. Its README says how to add one.</p>
      : <>
        <p className="reach-status">Notifications are on for this iPhone.{!Object.values(settings.prefs).some(Boolean) && " Nothing is sent while all the switches are off."}</p>
        <button type="button" className="reach-test" disabled={busy} onClick={() => void tryIt()}>{busy ? "Sending…" : "Send a test"}</button>
        {sent && <p className="reach-status" role="status">Sent. If nothing appears within a few seconds, check that a Focus is not silencing Covalent.</p>}
      </>}
    {error && <p className="reach-error" role="alert">{error}</p>}
  </>;
}
