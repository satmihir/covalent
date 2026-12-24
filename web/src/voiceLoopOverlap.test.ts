import assert from "node:assert/strict";
import { test } from "node:test";
import { VoiceLoop, type VoiceContext } from "./voiceLoop.ts";

test("a later sound cannot erase or reorder speech awaiting transcription", async () => {
  for (const later of ["", "and eggs"]) {
    const transcripts: ((text: string) => void)[] = [];
    const sent: { text: string; context?: VoiceContext }[] = [];
    let context: VoiceContext = { chatId: "chat", id: "first-question" };
    const loop = new VoiceLoop({
      context: () => context,
      transcribe: () => new Promise<string>((resolve) => transcripts.push(resolve)),
      send: async (text, binding) => { sent.push({ text, context: binding }); return null; },
      speak: () => ({ stop() {}, done: Promise.resolve() }),
      pending: () => false, cancel: () => {}, onStatus: () => {},
      onError: (error) => { throw error; },
    });
    const first = loop.heard(new Float32Array(4));
    context = { chatId: "chat", id: "second-question" };
    loop.speechStarted();
    const second = loop.heard(new Float32Array(4));
    // The later response arrives first; it must not overtake the earlier recording.
    transcripts[1](later);
    await Promise.resolve();
    assert.deepEqual(sent, []);
    transcripts[0]("add milk to the list");
    await Promise.all([first, second]);
    assert.deepEqual(sent, [
      { text: "add milk to the list", context: { chatId: "chat", id: "first-question" } },
      ...(later ? [{ text: later, context: { chatId: "chat", id: "second-question" } }] : []),
    ]);

    const lateFirst = loop.heard(new Float32Array(4));
    const lateSecond = loop.heard(new Float32Array(4));
    loop.close();
    transcripts[2]("not after close");
    transcripts[3]("nor this");
    await Promise.all([lateFirst, lateSecond]);
    assert.equal(sent.length, later ? 2 : 1);
  }

  // Barge-in must stop the earlier reply, but its asynchronous cancel must complete
  // before the next send or it can cancel the new reply instead.
  let finishCancel!: () => void;
  const cancel = new Promise<void>((resolve) => { finishCancel = resolve; });
  const sent: string[] = [];
  const loop = new VoiceLoop({
    transcribe: async () => sent.length ? "second" : "first",
    send: async (text) => { sent.push(text); return { chatId: "chat", replyId: text }; },
    speak: () => ({ stop() {}, done: new Promise<void>(() => {}) }),
    pending: () => true, cancel: () => cancel, onStatus: () => {}, onError: (error) => { throw error; },
  });
  await loop.heard(new Float32Array(4));
  loop.speechStarted();
  const next = loop.heard(new Float32Array(4));
  await Promise.resolve();
  await Promise.resolve();
  assert.deepEqual(sent, ["first"]);
  finishCancel();
  await next;
  assert.deepEqual(sent, ["first", "second"]);
});
