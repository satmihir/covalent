import { useEffect, useRef, useState } from "react";
import { api, describe } from "../api";
import { microphoneError, record, type Recording } from "../audio";
import { MicIcon, StopIcon } from "../icons";

type State = "idle" | "starting" | "recording" | "transcribing";
type Props = {
  disabled?: boolean;
  /** onText is handed the words once they are transcribed. */
  onText: (text: string) => void;
  /** onError is handed what went wrong, or null when a new recording starts. */
  onError: (message: string | null) => void;
  onActive: (active: boolean) => void;
};

/** joined adds dictated words to what is already typed. */
export const joined = (draft: string, words: string) => draft.trim() ? `${draft.trimEnd()} ${words}` : words;

/** Dictate is the chat's microphone button for the fields outside the chat. It shows only where the
 *  server can transcribe, and leaving the page releases the microphone. */
export function Dictate({ disabled = false, onText, onError, onActive }: Props) {
  const [available, setAvailable] = useState(false);
  const [state, setState] = useState<State>("idle");
  const recording = useRef<Recording | null>(null);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    void api.voice().then(voice => { if (mounted.current) setAvailable(voice); }, () => {});
    return () => {
      mounted.current = false;
      recording.current?.cancel();
      recording.current = null;
    };
  }, []);

  function show(next: State) { setState(next); onActive(next !== "idle"); }

  async function press() {
    if (state === "recording" && recording.current) {
      const capture = recording.current;
      recording.current = null;
      show("transcribing");
      try {
        const words = await api.transcribe(await capture.stop());
        if (mounted.current && words) onText(words);
      } catch (error) {
        if (mounted.current) onError(describe(error));
      } finally {
        if (mounted.current) show("idle");
      }
      return;
    }
    if (state !== "idle") return;
    onError(null);
    show("starting");
    try {
      const capture = await record();
      // Permission can be granted after the page was left.
      if (!mounted.current) return capture.cancel();
      recording.current = capture;
      show("recording");
    } catch (error) {
      if (!mounted.current) return;
      show("idle");
      onError(microphoneError(error));
    }
  }

  if (!available) return null;
  const label = state === "recording" ? "Stop dictating" : "Dictate";
  return <button type="button" className={`mic-button ${state}`} disabled={state === "starting" || state === "transcribing" || (disabled && state === "idle")}
    aria-label={label} title={state === "transcribing" ? "Transcribing…" : label} onClick={() => void press()}>
    {state === "recording" ? <StopIcon /> : state === "transcribing" ? <span className="spinner" /> : <MicIcon />}
  </button>;
}
