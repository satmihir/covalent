/** VoiceLoop holds voice mode's turn-taking rules apart from the microphone, network and
 *  speakers, which it is given, so the rules can be tested on their own. */

import { trimConversationText } from "./confirmation.ts";

export type VoiceStatus = "listening" | "transcribing" | "thinking" | "speaking";

/** Speech is a reply being read aloud. */
export type Speech = { stop: () => void; done: Promise<void> };

export type Reply = { chatId: string; replyId: string };
export type VoiceContext = { chatId: string | null; id: string | null };

export type VoiceDeps = {
  transcribe: (audio: Float32Array) => Promise<string>;
  /** send posts a spoken message and says where its reply will appear; null means it failed
   *  and the failure was already shown. */
  send: (text: string, context?: VoiceContext) => Promise<Reply | null>;
  /** Captured at utterance start by the detector, frozen before transcription awaits. */
  context?: () => VoiceContext | undefined;
  /** speak reads a reply aloud as it is written; onAudio runs when the first sound is due. */
  speak: (reply: Reply, onAudio: () => void) => Speech;
  /** pending reports whether a reply is still being written. */
  pending: (replyId: string) => boolean;
  /** cancel stops the chat's reply that is still being written. */
  cancel: (chatId: string) => unknown;
  onStatus: (status: VoiceStatus) => void;
  onError: (error: unknown) => void;
};

/** RETRIES bounds how often one reply is asked for again after its speech stream ends early,
 *  which happens when the model starts the reply over. */
const RETRIES = 5;

/** SpeechBroken is a speech stream that failed after it began, which is worth asking for again
 *  while its reply is still being written. */
export class SpeechBroken extends Error {}

/** epoch counts the interruptions before the turn began: a turn from an earlier epoch was stopped. */
type Turn = { epoch: number };

export class VoiceLoop {
  status: VoiceStatus = "listening";
  private epoch = 0;
  /** Replacing a turn silences late results. Only an interruption also cancels a late reply. */
  private turn: Turn = { epoch: 0 };
  private speech: Speech | null = null;
  /** The reply being waited for or read. A later sound sets it aside until its words are known. */
  private reply: Reply | null = null;
  // Transcriptions may finish out of order; admission must follow the order heard.
  private queue: Promise<void> = Promise.resolve();
  private generation = {};

  // A plain field, not a parameter property, so Node can run this file by stripping types.
  private deps: VoiceDeps;

  constructor(deps: VoiceDeps) {
    this.deps = deps;
  }

  /** Heard starts transcription immediately, but admits utterances in the order they ended. */
  heard(audio: Float32Array): Promise<void> {
    if (this.status === "speaking") this.interrupt();
    // This sound may be a cough. Only words replace the earlier message's reply.
    this.speech?.stop();
    this.speech = null;
    const turn = (this.turn = { epoch: this.epoch });
    const generation = this.generation;
    const context = this.deps.context?.();
    this.set("transcribing");
    // Attach a rejection handler immediately, even while an earlier utterance is pending.
    const transcript = this.deps.transcribe(audio).then(
      (text) => ({ text: trimConversationText(text) }),
      (error: unknown) => ({ error }),
    );
    const work = this.queue.then(async () => {
      const result = await transcript;
      if (generation !== this.generation) return;
      if ("error" in result) {
        this.deps.onError(result.error);
        return this.resume(turn);
      }
      if (!result.text) return this.resume(turn);
      if (turn === this.turn) this.set("thinking");
      if (this.reply) {
        // Finish cancellation before this message is admitted, so it cannot cancel this one.
        await this.drop();
        if (generation !== this.generation) return;
      }
      let reply: Reply | null;
      try {
        reply = await this.deps.send(result.text, context);
      } catch (error) {
        if (generation === this.generation) {
          if (turn === this.turn) this.fail(turn, error);
          else this.deps.onError(error);
        }
        return;
      }
      if (generation !== this.generation) return;
      if (!reply) return this.fail(turn, null);
      this.reply = reply;
      if (turn.epoch !== this.epoch) await this.drop();
      else if (turn === this.turn) this.play(turn, reply, RETRIES);
    });
    this.queue = work;
    return work;
  }

  /** SpeechStarted is the user talking over the assistant, which stops it. */
  speechStarted(): void {
    if (this.status === "thinking" || this.status === "speaking") this.interrupt();
  }

  /** Interrupt stops the current turn's reply, canceling it if still being written. */
  interrupt(): void {
    this.turn = { epoch: ++this.epoch };
    this.speech?.stop();
    this.speech = null;
    // Finish cancellation before a later message is admitted, so it cannot cancel that message.
    const dropped = this.drop();
    this.queue = this.queue.then(() => dropped);
    this.set("listening");
  }

  /** Drop forgets the reply, canceling it if still being written. */
  private async drop(): Promise<void> {
    const reply = this.reply;
    this.reply = null;
    if (reply && this.deps.pending(reply.replyId)) await Promise.resolve(this.deps.cancel(reply.chatId)).catch(() => {});
  }

  /** Resume goes back to the reply that a sound without words set aside, or to listening. */
  private resume(turn: Turn): void {
    if (turn !== this.turn) return;
    if (!this.reply) return this.set("listening");
    this.set("thinking");
    this.play(turn, this.reply, RETRIES);
  }

  /** Close stops listening for this loop's results and the speech, and lets a reply still being
   *  written finish as text. */
  close(): void {
    this.generation = {};
    this.queue = Promise.resolve();
    this.turn = { epoch: this.epoch };
    this.speech?.stop();
    this.speech = null;
    this.reply = null;
  }

  /** Pause stops the speech and ignores late results, as close does, but the loop stays open:
   *  the next utterance starts a turn as usual. A reply still being written finishes as text. */
  pause(): void {
    this.close();
    this.set("listening");
  }

  private play(turn: Turn, reply: Reply, retries: number): void {
    const speech = this.deps.speak(reply, () => {
      if (turn === this.turn) this.set("speaking");
    });
    this.speech = speech;
    speech.done.then(
      () => {
        if (turn !== this.turn) return;
        if (this.deps.pending(reply.replyId) && retries > 0) return this.play(turn, reply, retries - 1);
        this.speech = null;
        this.reply = null;
        this.set("listening");
      },
      (error) => {
        const again = error instanceof SpeechBroken && turn === this.turn && this.deps.pending(reply.replyId) && retries > 0;
        if (again) this.play(turn, reply, retries - 1);
        else this.fail(turn, error);
      },
    );
  }

  private fail(turn: Turn, error: unknown): void {
    if (turn !== this.turn) return;
    if (error !== null) this.deps.onError(error);
    this.speech = null;
    this.reply = null;
    this.set("listening");
  }

  private set(status: VoiceStatus): void {
    if (this.status === status) return;
    this.status = status;
    this.deps.onStatus(status);
  }
}
