import assert from "node:assert/strict";
import { test } from "node:test";
import type { Message } from "./api.ts";
import { pairedReply } from "./pairedReply.ts";
import { SpeechBroken, VoiceLoop, type Reply, type VoiceDeps, type VoiceStatus } from "./voiceLoop.ts";

/** Deferred is a promise the test settles by hand. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}

/** Settle lets the loop react to promises the test just settled. */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

/** Fake records what the loop asks of the world and lets the test answer each request. */
function fake() {
  const statuses: VoiceStatus[] = [];
  const transcripts: ReturnType<typeof deferred<string>>[] = [];
  const sends: { text: string; reply: ReturnType<typeof deferred<Reply | null>> }[] = [];
  const speeches: { reply: Reply; onAudio: () => void; done: ReturnType<typeof deferred<void>>; stopped: boolean }[] = [];
  const pending = new Set<string>();
  const cancelled: string[] = [];
  const errors: unknown[] = [];
  const deps: VoiceDeps = {
    transcribe: () => {
      const d = deferred<string>();
      transcripts.push(d);
      return d.promise;
    },
    send: (text) => {
      const reply = deferred<Reply | null>();
      sends.push({ text, reply });
      return reply.promise;
    },
    speak: (reply, onAudio) => {
      const speech = { reply, onAudio, done: deferred<void>(), stopped: false };
      speeches.push(speech);
      return { stop: () => (speech.stopped = true), done: speech.done.promise };
    },
    pending: (id) => pending.has(id),
    cancel: (chatId) => cancelled.push(chatId),
    onStatus: (status) => statuses.push(status),
    onError: (error) => errors.push(error),
  };
  return { loop: new VoiceLoop(deps), statuses, transcripts, sends, speeches, pending, cancelled, errors };
}

const audio = new Float32Array(16);

/** Ask runs one turn up to a reply being spoken, and returns that reply. */
async function ask(f: ReturnType<typeof fake>, text: string, replyId: string): Promise<Reply> {
  void f.loop.heard(audio);
  f.transcripts.at(-1)!.resolve(text);
  await settle();
  const reply = { chatId: "chat", replyId };
  f.pending.add(replyId);
  f.sends.at(-1)!.reply.resolve(reply);
  await settle();
  return reply;
}

test("a turn is heard, sent, read aloud as it arrives, and then the loop listens again", async () => {
  const f = fake();
  const reply = await ask(f, "what rises?", "r1");
  assert.deepEqual(f.sends.map((s) => s.text), ["what rises?"]);
  assert.deepEqual(f.speeches.map((s) => s.reply), [reply]);
  assert.equal(f.loop.status, "thinking");
  f.speeches[0].onAudio();
  assert.equal(f.loop.status, "speaking");
  f.pending.delete("r1");
  f.speeches[0].done.resolve();
  await settle();
  assert.deepEqual(f.statuses, ["transcribing", "thinking", "speaking", "listening"]);
  assert.deepEqual(f.cancelled, []);
});

test("silence that transcribes to nothing sends nothing", async () => {
  const f = fake();
  void f.loop.heard(audio);
  f.transcripts[0].resolve("  ");
  await settle();
  assert.equal(f.sends.length, 0);
  assert.equal(f.loop.status, "listening");
});

test("talking over a reply still being written stops it and cancels it", async () => {
  const f = fake();
  await ask(f, "tell me everything", "r1");
  f.speeches[0].onAudio();
  f.loop.speechStarted();
  assert.equal(f.speeches[0].stopped, true);
  assert.deepEqual(f.cancelled, ["chat"]);
  assert.equal(f.loop.status, "listening");
  // The stopped speech finishing later changes nothing.
  f.speeches[0].done.resolve();
  await settle();
  assert.equal(f.speeches.length, 1);
  await ask(f, "actually, just one thing", "r2");
  assert.equal(f.speeches.at(-1)!.reply.replyId, "r2");
});

test("talking over a reply that is finished only stops the speech", async () => {
  const f = fake();
  await ask(f, "hi", "r1");
  f.speeches[0].onAudio();
  f.pending.delete("r1");
  f.loop.speechStarted();
  assert.equal(f.speeches[0].stopped, true);
  assert.deepEqual(f.cancelled, []);
});

test("starting to talk while the last words are transcribed does not drop them", async () => {
  const f = fake();
  void f.loop.heard(audio);
  f.loop.speechStarted();
  f.transcripts[0].resolve("first words");
  await settle();
  assert.deepEqual(f.sends.map((s) => s.text), ["first words"]);
});

test("a message overtaken by a newer utterance has its reply cancelled and never read", async () => {
  const f = fake();
  void f.loop.heard(audio);
  f.transcripts[0].resolve("first");
  await settle();
  void f.loop.heard(audio);
  f.pending.add("r1");
  f.sends[0].reply.resolve({ chatId: "chat", replyId: "r1" });
  await settle();
  // Until the later sound turns out to have words, it may be a cough.
  assert.deepEqual(f.cancelled, []);
  assert.equal(f.speeches.length, 0);
  assert.equal(f.loop.status, "transcribing");
  f.transcripts[1].resolve("second");
  await settle();
  assert.deepEqual(f.cancelled, ["chat"]);
  assert.deepEqual(f.sends.map((s) => s.text), ["first", "second"]);
  assert.equal(f.speeches.length, 0);
});

test("a cough after a message neither cancels its reply nor keeps it from being read", async () => {
  for (const sentFirst of [false, true]) {
    const f = fake();
    void f.loop.heard(audio);
    if (sentFirst) {
      f.transcripts[0].resolve("add milk");
      await settle();
    }
    void f.loop.heard(audio);
    f.transcripts[0].resolve("add milk");
    await settle();
    f.pending.add("r1");
    f.sends[0].reply.resolve({ chatId: "chat", replyId: "r1" });
    await settle();
    f.transcripts[1].resolve("");
    await settle();
    assert.deepEqual(f.cancelled, []);
    assert.deepEqual(f.speeches.map((s) => s.reply.replyId), ["r1"]);
    assert.equal(f.loop.status, "thinking");
  }
});

test("a message stopped while a later sound is transcribed has its reply canceled", async () => {
  const f = fake();
  void f.loop.heard(audio);
  void f.loop.heard(audio);
  f.loop.interrupt();
  f.transcripts[0].resolve("first");
  await settle();
  f.pending.add("r1");
  f.sends[0].reply.resolve({ chatId: "chat", replyId: "r1" });
  await settle();
  f.transcripts[1].resolve("");
  await settle();
  assert.deepEqual(f.cancelled, ["chat"]);
  assert.equal(f.speeches.length, 0);
  assert.equal(f.loop.status, "listening");
});

test("a speech stream that breaks is asked for again only while its reply is being written", async () => {
  const f = fake();
  await ask(f, "hi", "r1");
  f.speeches[0].done.reject(new SpeechBroken("broken"));
  await settle();
  assert.equal(f.speeches.length, 2);
  assert.deepEqual(f.errors, []);
  f.pending.delete("r1");
  f.speeches[1].done.reject(new SpeechBroken("broken"));
  await settle();
  assert.equal(f.speeches.length, 2);
  assert.equal(f.errors.length, 1);
  assert.equal(f.loop.status, "listening");
});

test("a speech stream that ends while the reply is rewritten is asked for again, a few times", async () => {
  const f = fake();
  await ask(f, "hi", "r1");
  for (let i = 0; i < 7; i++) {
    f.speeches.at(-1)!.done.resolve();
    await settle();
  }
  assert.equal(f.speeches.length, 6, "the first request and five more");
  assert.equal(f.loop.status, "listening");
});

test("ending voice mode stops the speech and lets the reply finish as text", async () => {
  const f = fake();
  await ask(f, "hi", "r1");
  f.speeches[0].onAudio();
  f.loop.close();
  assert.equal(f.speeches[0].stopped, true);
  assert.deepEqual(f.cancelled, []);
  f.speeches[0].done.resolve();
  await settle();
  assert.equal(f.speeches.length, 1);
});

test("pausing stops the speech, lets the reply finish as text, and the next turn works", async () => {
  const f = fake();
  await ask(f, "hi", "r1");
  f.speeches[0].onAudio();
  f.loop.pause();
  assert.equal(f.speeches[0].stopped, true);
  assert.deepEqual(f.cancelled, []);
  assert.equal(f.loop.status, "listening");
  // The paused reply's speech ending late starts nothing.
  f.speeches[0].done.resolve();
  await settle();
  assert.equal(f.speeches.length, 1);
  await ask(f, "again", "r2");
  assert.equal(f.speeches.length, 2);
  assert.equal(f.loop.status, "thinking");
});

for (const action of ["close", "pause"] as const) {
  test(`${action} lets a reply finish as text even if the send is still in flight`, async () => {
    const f = fake();
    const heard = f.loop.heard(audio);
    f.transcripts[0].resolve("hi");
    await settle();
    assert.equal(f.sends.length, 1);

    f.loop[action]();
    const resumed = action === "pause" ? f.loop.heard(audio) : null;
    f.pending.add("r1");
    f.sends[0].reply.resolve({ chatId: "chat", replyId: "r1" });
    await heard;

    assert.deepEqual(f.cancelled, []);
    assert.equal(f.speeches.length, 0);

    if (resumed) {
      f.transcripts[1].resolve("again");
      await settle();
      const next = { chatId: "chat", replyId: "r2" };
      f.sends[1].reply.resolve(next);
      await resumed;
      assert.deepEqual(f.speeches.map((s) => s.reply), [next]);
    }
  });
}

test("a failure is reported and the loop listens again", async () => {
  const f = fake();
  void f.loop.heard(audio);
  f.transcripts[0].reject(new Error("offline"));
  await settle();
  assert.equal((f.errors[0] as Error).message, "offline");
  assert.equal(f.loop.status, "listening");
  void f.loop.heard(audio);
  f.transcripts[1].resolve("hello");
  await settle();
  f.sends[0].reply.resolve(null);
  await settle();
  assert.equal(f.errors.length, 1, "a failed send was already shown");
  assert.equal(f.loop.status, "listening");
});

test("a spoken send gets its own reply with a trailing notice or on replay", () => {
  const row = (id: string, role: Message["role"], chat_id = "a") => ({ id, role, chat_id });
  const reply = row("reply", "assistant");
  const first = [row("request", "user"), reply, row("notice", "notice")];
  const replay = [...first, row("next", "user"), row("later", "assistant")];
  assert.equal(pairedReply(first, "a", "request"), reply);
  assert.equal(pairedReply(replay, "a", "request"), reply);
  assert.equal(pairedReply(replay, "b", "request"), undefined);
  assert.equal(pairedReply(replay, "a", "notice"), undefined);
  assert.equal(pairedReply([row("request", "user"), row("other", "assistant", "b")], "a", "request"), undefined);
});


test("raw natural speech keeps its utterance-start context while transcription is in flight", async () => {
  const transcript = deferred<string>();
  let context = { chatId: "chat", id: "original-question" };
  const sent: unknown[] = [];
  const loop = new VoiceLoop({
    context: () => context,
    transcribe: () => transcript.promise,
    send: async (text, binding) => { sent.push({ text, binding }); return null; },
    speak: () => ({ stop: () => {}, done: Promise.resolve() }),
    pending: () => false,
    cancel: () => {},
    onStatus: () => {},
    onError: (error) => { throw error; },
  });
  const heard = loop.heard(audio);
  context = { chatId: "chat", id: "new-question" };
  transcript.resolve("I guess the second one");
  await heard;
  assert.deepEqual(sent, [{ text: "I guess the second one", binding: { chatId: "chat", id: "original-question" } }]);
});


test("a completed clarification is spoken once and the next utterance captures its new target", async () => {
  let context = { chatId: "chat", id: "original-widget" };
  const sent: unknown[] = [];
  const spoken: Reply[] = [];
  const transcripts = ["I guess either one", "the second one"];
  const loop = new VoiceLoop({
    context: () => context,
    transcribe: async () => transcripts.shift()!,
    send: async (text, binding) => {
      sent.push({ text, binding });
      const request = `request-${sent.length}`;
      const replyId = sent.length === 1 ? "clarification" : "continuation";
      const reply = pairedReply([
        { id: request, role: "user", chat_id: "chat" },
        { id: replyId, role: "assistant", chat_id: "chat" },
        { id: "notice", role: "notice", chat_id: "chat" },
      ], "chat", request)!;
      if (sent.length === 1) context = { chatId: "chat", id: "clarified-widget" };
      return { chatId: reply.chat_id, replyId: reply.id };
    },
    speak: (reply, onAudio) => { spoken.push(reply); onAudio(); return { stop: () => {}, done: Promise.resolve() }; },
    pending: () => false,
    cancel: () => assert.fail("completed clarification must not be cancelled"),
    onStatus: () => {},
    onError: (error) => { throw error; },
  });
  await loop.heard(audio);
  await settle();
  assert.equal(loop.status, "listening");
  await loop.heard(audio);
  await settle();
  assert.deepEqual(sent, [
    { text: "I guess either one", binding: { chatId: "chat", id: "original-widget" } },
    { text: "the second one", binding: { chatId: "chat", id: "clarified-widget" } },
  ]);
  assert.deepEqual(spoken, [{ chatId: "chat", replyId: "clarification" }, { chatId: "chat", replyId: "continuation" }]);
  assert.equal(loop.status, "listening");
});
