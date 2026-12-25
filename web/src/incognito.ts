// No runtime import of ./api: the Node tests load this file without a bundler.

/** INCOGNITO_PATH is the address of the incognito view; the chat's ID never appears in it. */
export const INCOGNITO_PATH = "/incognito";

/** EndsIncognito reports whether spoken words ask to end the incognito chat. */
export function endsIncognito(text: string): boolean {
  const words = text.toLowerCase().replace(/[^\p{L}\p{N}\s]/gu, " ").split(/\s+/).filter(Boolean);
  if (words[0] === "please") words.shift();
  if (words[words.length - 1] === "please") words.pop();
  const [verb, noun, extra, ...rest] = words;
  if (rest.length || !["end", "exit", "leave", "stop", "close", "quit"].includes(verb)) return false;
  return noun === "incognito" && (extra === undefined || extra === "mode" || extra === "chat");
}

/** IncognitoGone reports whether a request failed because the incognito chat no longer exists:
 *  it was ended, idled out, or Covalent restarted. */
export function incognitoGone(error: unknown): boolean {
  if (!(error instanceof Error) || !("status" in error) || !("code" in error)) return false;
  const { status, code } = error as Error & { status: unknown; code: unknown };
  return status === 410 || (status === 404 && code === "not_found");
}

/** IncognitoCue plays two short falling tones, made here, so voice mode says it is incognito
 *  without asking any provider to speak. */
export function incognitoCue(): void {
  try {
    const Context = window.AudioContext ?? (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
    if (!Context) return;
    const audio = new Context();
    const start = audio.currentTime + 0.02;
    [660, 440].forEach((frequency, i) => {
      const tone = audio.createOscillator();
      const gain = audio.createGain();
      tone.frequency.value = frequency;
      const at = start + i * 0.16;
      gain.gain.setValueAtTime(0, at);
      gain.gain.linearRampToValueAtTime(0.12, at + 0.02);
      gain.gain.linearRampToValueAtTime(0, at + 0.14);
      tone.connect(gain).connect(audio.destination);
      tone.start(at);
      tone.stop(at + 0.15);
    });
    setTimeout(() => void audio.close(), 600);
  } catch {
    // The cue is a courtesy; the label on screen says the same.
  }
}
