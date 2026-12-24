import assert from "node:assert/strict";
import { test } from "node:test";
import { VoiceLoop } from "./voiceLoop.ts";

test("a failed speech stream reports its error and leaves speaking mode", async () => {
  let rejectSpeech!: (error: Error) => void;
  let onAudio!: () => void;
  const done = new Promise<void>((_, reject) => { rejectSpeech = reject; });
  const errors: unknown[] = [];
  const loop = new VoiceLoop({
    transcribe: async () => "hello",
    send: async () => ({ chatId: "chat", replyId: "reply" }),
    speak: (_, onStart) => { onAudio = onStart; return { stop() {}, done }; },
    pending: () => true,
    cancel() {}, onStatus() {}, onError: (error) => errors.push(error),
  });
  await loop.heard(new Float32Array());
  onAudio();
  assert.equal(loop.status, "speaking");
  rejectSpeech(new Error("Reading aloud failed. Please try again."));
  await done.catch(() => {});
  assert.equal(loop.status, "listening");
  assert.match((errors[0] as Error).message, /Reading aloud failed/);
});
