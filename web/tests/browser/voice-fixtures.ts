import { expect, type Page } from "@playwright/test";
import { deferred } from "./confirmation-fixtures";

type DetectorWindow = Window & { widgetVoiceDetector: { start: () => void; end: () => void } };

/** Replace only the external detector at Vite's dependency boundary. Voice.tsx, Listen,
 * VoiceLoop, WAV encoding, and App's captured-context/send path remain real. The existing
 * fixture blocks /api/listen WebSockets, so real Voice falls back to our HTTP transcript.
 * No microphone permissions, ONNX assets, native bridge, or production test hooks are used.
 * These widget projects run against Vite; this is not coverage of the production bundle. */
export async function mockVoice(page: Page) {
  await page.route(/\/node_modules\/\.vite\/deps\/@ricky0123_vad-web\.js(?:\?.*)?$/, (route) => route.fulfill({
    contentType: "text/javascript",
    body: `
      export const MicVAD = {
        async new(options) {
          let destroyed = false;
          window.widgetVoiceDetector = {
            start() {
              if (destroyed) throw new Error("Detector was destroyed");
              options.onSpeechStart();
              options.onSpeechRealStart();
            },
            end() {
              if (destroyed) throw new Error("Detector was destroyed");
              options.onSpeechEnd(new Float32Array(1600));
            },
          };
          return { start: async () => {}, pause: async () => {}, destroy: async () => { destroyed = true; } };
        },
      };
      export default { MicVAD };
    `,
  }));
  let transcript = "";
  let gate: { arrived: ReturnType<typeof deferred>; release: ReturnType<typeof deferred> } | null = null;
  let transcriptions = 0;
  await page.route("**/api/transcribe", async (route) => {
    expect(route.request().method()).toBe("POST");
    expect(route.request().headers()["content-type"]).toBe("audio/wav");
    expect(route.request().postDataBuffer()?.subarray(0, 4).toString()).toBe("RIFF");
    const text = transcript;
    const held = gate;
    gate = null;
    transcriptions++;
    if (held) { held.arrived.resolve(); await held.release.promise; }
    await route.fulfill({ json: { text } });
  });
  const speechRequests: string[] = [];
  await page.route(/\/api\/chats\/[^/]+\/messages\/[^/]+\/speech$/, (route) => {
    expect(route.request().method()).toBe("GET");
    speechRequests.push(new URL(route.request().url()).pathname);
    return route.fulfill({ contentType: "application/octet-stream", body: Buffer.alloc(0) });
  });
  const start = () => page.evaluate(() => (window as unknown as DetectorWindow).widgetVoiceDetector.start());
  const end = async (text: string) => {
    transcript = text;
    await page.evaluate(() => (window as unknown as DetectorWindow).widgetVoiceDetector.end());
  };
  return {
    start,
    end,
    async say(text: string) { await start(); await end(text); },
    holdTranscript() {
      const held = { arrived: deferred(), release: deferred() };
      gate = held;
      return held;
    },
    get transcriptions() { return transcriptions; },
    get speechRequests() { return [...speechRequests]; },
  };
}

export const voiceStatus = (page: Page) => page.getByRole("region", { name: "Voice mode", exact: true }).getByRole("status");
export async function startVoice(page: Page) {
  await page.getByRole("button", { name: "Start voice mode", exact: true }).click();
  await expect(voiceStatus(page)).toHaveText("Listening");
}
