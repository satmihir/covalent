import { request } from "./api.ts";
import type { PhoneState } from "./nativeApp";

export type Preferences = { question: boolean; ended: boolean; late: boolean; pull?: boolean };
export type PushSettings = { key: string; prefs: Preferences;
  /** phone says whether Covalent has the Apple key that reaches the iPhone app. */
  phone?: boolean };

/** VAPID's uncompressed point is sent as base64url, not as UTF-8 bytes. */
export function keyBytes(key: string): Uint8Array<ArrayBuffer> {
  const binary = atob(key.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - key.length % 4) % 4));
  return Uint8Array.from(binary, c => c.charCodeAt(0));
}

export function sameKey(actual: ArrayBuffer | null | undefined, expected: Uint8Array): boolean {
  if (!actual) return false;
  const bytes = new Uint8Array(actual);
  return bytes.length === expected.length && bytes.every((byte, i) => byte === expected[i]);
}

export async function saveSubscription(subscription: PushSubscription): Promise<void> {
  await request("POST", "/api/push/subscriptions", subscription.toJSON());
}

export async function subscribe(registration: ServiceWorkerRegistration, key: string): Promise<void> {
  const subscription = await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: keyBytes(key) });
  await saveSubscription(subscription);
}

/** Restore server state after a service has dropped a subscription, without asking permission. */
export async function restoreSubscription(registration: ServiceWorkerRegistration | undefined, key: string): Promise<boolean> {
  if (!registration) return false;
  const subscription = await registration.pushManager.getSubscription();
  if (!subscription) return false;
  if (!sameKey(subscription.options?.applicationServerKey, keyBytes(key))) {
    if (!await subscription.unsubscribe()) throw new Error("The old notification subscription could not be removed.");
    await subscribe(registration, key);
  } else {
    await saveSubscription(subscription);
  }
  return true;
}

/** sendTest asks for one notification on this device only. */
export async function sendTest(): Promise<void> {
  const registration = await navigator.serviceWorker.getRegistration("/");
  const subscription = await registration?.pushManager.getSubscription();
  if (!subscription) throw new Error("This device is not signed up. Reload the page and turn notifications on again.");
  await request("POST", "/api/push/test", { endpoint: subscription.toJSON().endpoint });
}

/** savePhone tells Covalent how to reach this phone, whose token iOS may have changed. */
export async function savePhone(phone: PhoneState): Promise<void> {
  if (phone.state === "on") await request("POST", "/api/push/phones", { token: phone.token, app: phone.app });
}

export async function testPhone(phone: PhoneState): Promise<void> {
  if (phone.state === "on") await request("POST", "/api/push/test", { phone: phone.token });
}

export function unsupportedMessage(native: boolean, userAgent: string, secure: boolean): string {
  if (native) return "This version of the iPhone app cannot do notifications. Install the current one from Xcode.";
  if (/iPhone|iPad|iPod/i.test(userAgent) || (/Macintosh/i.test(userAgent) && typeof navigator !== "undefined" && navigator.maxTouchPoints > 1)) {
    return "Open Covalent in Safari and add it to the Home Screen, then turn notifications on there.";
  }
  if (!secure) return "Notifications need Covalent to be opened over HTTPS.";
  return "This browser cannot do notifications. On an iPhone, open Covalent in Safari and add it to the Home Screen.";
}
