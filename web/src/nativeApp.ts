/** NativeApp is the iPhone app when this page is shown inside it; null in a browser. There,
 *  voice mode is the app's own, which keeps running with the phone locked. Posting a chat's ID
 *  starts it in that chat, and posting null ends it. */
type NativeApp = { postMessage: (message: { voice: string | null }) => void };

/** PhoneState is whether the app may notify: off until the user is asked, or on with the token
 *  that reaches this phone. */
export type PhoneState = { state: "off" | "denied" } | { state: "on"; token: string; app: string };
type NativeNotifications = { postMessage: (message: "state" | "ask") => Promise<PhoneState> };

type Webkit = { messageHandlers?: { covalent?: NativeApp; covalentNotifications?: NativeNotifications } };

export const nativeApp: NativeApp | null =
  (window as { webkit?: Webkit }).webkit?.messageHandlers?.covalent ?? null;

/** nativeNotifications is the app's own notifications; null in a browser and in older apps. */
export const nativeNotifications: NativeNotifications | null =
  (window as { webkit?: Webkit }).webkit?.messageHandlers?.covalentNotifications ?? null;

/** VOICE_ENDED is the window event the app sends when its voice mode has ended. Its detail is
 *  the reason, when it ended because something failed. */
export const VOICE_ENDED = "covalent-voice-ended";
