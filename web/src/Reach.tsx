import { useCallback, useEffect, useRef, useState } from "react";
import { describe, request } from "./api";
import { nativeApp, nativeNotifications } from "./nativeApp";
import { PhoneReach } from "./PhoneReach";
import { restoreSubscription, sendTest, subscribe, unsupportedMessage, type Preferences, type PushSettings } from "./push";
import "./reach.css";

const rows: { key: keyof Preferences; label: string; detail: string }[] = [
  { key: "question", label: "When a job is stuck on you", detail: "With the choice right there, so you can answer without opening it." },
  { key: "pull", label: "When a pull request needs you", detail: "It is ready to merge, or a check failed." },
  { key: "ended", label: "When a job is finished", detail: "One line on what you got." },
  { key: "late", label: "When it runs well over", detail: "The new time." },
];
const blocked = "Notifications are blocked for Covalent. You can allow them in your browser's settings.";

export function Reach() {
  const [settings, setSettings] = useState<PushSettings | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [enabling, setEnabling] = useState(false);
  const [subscribed, setSubscribed] = useState(false);
  const [test, setTest] = useState<"idle" | "sending" | "sent">("idle");
  const supported = !nativeApp && window.isSecureContext && "serviceWorker" in navigator && "PushManager" in window && "Notification" in window;
  const [permission, setPermission] = useState<NotificationPermission>(() => supported ? Notification.permission : "default");
  // Start pending on the first render, not in an effect after the button has painted.
  const [checking, setChecking] = useState(() => supported && Notification.permission === "granted");
  const checkVersion = useRef(0);
  const [reload, setReload] = useState(0);

  useEffect(() => {
    let active = true;
    setLoadError(null);
    request<PushSettings>("GET", "/api/push").then(value => {
      if (active) setSettings(value);
    }, reason => { if (active) setLoadError(describe(reason)); });
    return () => { active = false; };
  }, [reload]);

  useEffect(() => {
    if (!settings || !supported || permission !== "granted") return;
    let active = true;
    const version = ++checkVersion.current;
    const current = () => active && checkVersion.current === version;
    setChecking(true);
    // A stalled browser or server must not leave the controls unavailable indefinitely.
    const timer = window.setTimeout(() => { if (current()) setChecking(false); }, 3000);
    navigator.serviceWorker.getRegistration("/")
      .then(registration => restoreSubscription(registration, settings.key))
      .then(found => { if (current()) setSubscribed(found); }, reason => {
        if (current()) { setSubscribed(false); setError(`Could not restore notifications: ${describe(reason)}`); }
      }).finally(() => { window.clearTimeout(timer); if (current()) setChecking(false); });
    return () => { active = false; window.clearTimeout(timer); };
  // This check is for a subscription that existed on load, not one the click is creating.
  }, [settings?.key, supported]);

  const change = useCallback(async (key: keyof Preferences) => {
    if (!settings || saving) return;
    setSaving(true); setError(null);
    try {
      const result = await request<PushSettings>("PUT", "/api/push/prefs", { [key]: !(settings.prefs[key] ?? true) });
      setSettings(result);
    } catch (reason) { setError(`Could not change notification settings: ${describe(reason)}`); }
    finally { setSaving(false); }
  }, [settings, saving]);

  async function turnOn() {
    // The permission request must be made in the click's synchronous gesture on Safari.
    try {
      const requested = Notification.requestPermission();
      // A late result from the earlier background check cannot overwrite this attempt.
      checkVersion.current++;
      setChecking(false); setEnabling(true); setError(null);
      const result = await requested;
      setPermission(result);
      if (result !== "granted") return;
      if (!settings) return;
      await navigator.serviceWorker.register("/sw.js");
      const registration = await navigator.serviceWorker.ready;
      if (!await restoreSubscription(registration, settings.key)) await subscribe(registration, settings.key);
      setSubscribed(true);
    } catch (reason) { setError(`Could not turn on notifications: ${describe(reason)}`); }
    finally { setEnabling(false); }
  }

  async function tryIt() {
    setTest("sending"); setError(null);
    try { await sendTest(); setTest("sent"); }
    catch (reason) { setTest("idle"); setError(`Could not send a test: ${describe(reason)}`); }
  }

  return <section className="reach" aria-labelledby="reach-heading">
    <h2 id="reach-heading">When should I reach you?</h2>
    <p className="reach-intro">Everything else waits until you look.</p>
    <div className="reach-rows" aria-busy={!settings && !loadError}>
      {rows.map(row => <div className="reach-row" key={row.key}>
        <div className="reach-copy"><div className="reach-label">{row.label}</div><div className="reach-detail" id={`reach-${row.key}-detail`}>{row.detail}</div></div>
        {settings ? <button type="button" className="reach-switch" role="switch" aria-label={row.label}
          aria-describedby={`reach-${row.key}-detail`} aria-checked={settings.prefs[row.key] ?? true}
          disabled={saving || enabling} onClick={() => void change(row.key)}><span /></button> : <span className="reach-placeholder" aria-hidden="true" />}
      </div>)}
    </div>
    {loadError && <p className="reach-error" role="alert">Could not load notification settings: {loadError} <button type="button" onClick={() => setReload(n => n + 1)}>Try again</button></p>}
    {error && <p className="reach-error" role="alert">{error}</p>}
    <div className="reach-device">
      {nativeNotifications ? settings && <PhoneReach settings={settings} /> : !supported ? <p className="reach-status">{unsupportedMessage(!!nativeApp, navigator.userAgent, window.isSecureContext)}</p> :
        permission === "denied" ? <p className="reach-status">{blocked}</p> : checking ? null : subscribed ? <>
          <p className="reach-status">Notifications are on for this device.{settings && !Object.values(settings.prefs).some(Boolean) && " Nothing is sent while all the switches are off."}</p>
          <button type="button" className="reach-test" disabled={test === "sending"} onClick={() => void tryIt()}>{test === "sending" ? "Sending…" : "Send a test"}</button>
          {test === "sent" && <p className="reach-status" role="status">Sent. If nothing appears within a few seconds, this device is hiding it: allow notifications for your browser in the system settings, and check that Do Not Disturb is off.</p>}
        </> :
        settings && <button type="button" className="reach-enable" disabled={enabling || saving} onClick={() => void turnOn()}>Turn on notifications</button>}
    </div>
  </section>;
}
