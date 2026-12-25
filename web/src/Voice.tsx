import { MicVAD } from "@ricky0123/vad-web";
import { useEffect, useRef, useState } from "react";
import { api, describe } from "./api";
import { play, wav } from "./audio";
import { CloseIcon, IncognitoIcon, MicIcon, MicOffIcon } from "./icons";
import { incognitoCue } from "./incognito";
import { Listen } from "./listen";
import { VoiceLoop, type Reply, type VoiceStatus, type VoiceContext } from "./voiceLoop";

/** RATE is the sample rate of the utterances the speech detector hands over. */
const RATE = 16000;

type Props = {
  /** incognito marks voice mode in a chat that is not saved, on screen and with a cue. */
  incognito?: boolean;
  /** send posts a spoken message and says where its reply will appear, or null on failure. */
  send: (text: string, context?: VoiceContext) => Promise<Reply | null>;
  onUtteranceStart: () => VoiceContext;
  pending: (replyId: string) => boolean;
  /** False as soon as the parent closes voice, even before effect cleanup. */
  allowed: () => boolean;
  cancel: (chatId: string) => void | Promise<void>;
  /** searching is true while the reply being waited for searches the web. */
  searching: boolean;
  onError: (text: string) => void;
  onClose: () => void;
};

function label(status: VoiceStatus | "starting", muted: boolean, searching: boolean, paused: boolean): string {
  if (paused) return "Paused · tap to resume";
  switch (status) {
    case "starting":
      return "Starting the microphone…";
    case "listening":
      return muted ? "Muted" : "Listening";
    case "transcribing":
      return "Transcribing…";
    case "thinking":
      return searching ? "Searching the web…" : "Thinking…";
    case "speaking":
      return "Speaking · tap to interrupt";
  }
}

/** Voice is voice mode: it listens, sends what it hears as a message, and reads the reply aloud,
 *  until closed. The thread above shows the same conversation as text. */
export function Voice({ incognito = false, send, pending, allowed, cancel, searching, onError, onClose, onUtteranceStart }: Props) {
  const [status, setStatus] = useState<VoiceStatus | "starting">("starting");
  const [muted, setMuted] = useState(false);
  const [paused, setPaused] = useState(false);
  const [level, setLevel] = useState(0);
  const loop = useRef<VoiceLoop | null>(null);
  const detector = useRef<MicVAD | null>(null);
  const listening = useRef<Listen | null>(null);
  const resume = useRef<() => void>(() => {});
  const mutedNow = useRef(false);
  mutedNow.current = muted;
  // Callbacks change on every render of the app; the loop always calls the latest ones.
  const utterance = useRef<VoiceContext | undefined>(undefined);
  const latest = useRef({ send, pending, allowed, cancel, onError, onClose, onUtteranceStart });
  const incognitoAtStart = useRef(incognito);
  latest.current = { send, pending, allowed, cancel, onError, onClose, onUtteranceStart };

  useEffect(() => {
    let closed = false;
    // Made while handling the click that opened voice mode, so browsers let it play later.
    const speakers = new AudioContext();
    // Speech streams to the server as it is spoken; a turn it could not stream is sent whole.
    const listen = new Listen(`${location.protocol === "https:" ? "wss:" : "ws:"}//${location.host}/api/listen`);
    listening.current = listen;
    const voice = new VoiceLoop({
      transcribe: (audio) => listen.commit().catch(() => api.transcribe(wav(audio, RATE))),
      context: () => utterance.current,
      send: (text, context) => latest.current.send(text, context),
      speak: (reply, onAudio) => latest.current.allowed()
        ? play(api.speechUrl(reply.chatId, reply.replyId), onAudio, speakers)
        : { stop() {}, done: Promise.resolve() },
      pending: (replyId) => latest.current.allowed() && latest.current.pending(replyId),
      cancel: (chatId) => latest.current.cancel(chatId),
      onStatus: setStatus,
      onError: (error) => latest.current.onError(describe(error)),
    });
    loop.current = voice;

    // A phone takes the microphone away when it locks or another app comes to the front.
    // Voice mode then pauses, and a tap starts it again with a new microphone.
    let paused_ = false;
    let stream: MediaStream | null = null;

    // The screen stays on while voice mode is open, so a phone does not lock mid-conversation.
    // Browsers drop the lock whenever the page is hidden, so it is asked for again on return.
    let lock: WakeLockSentinel | null = null;
    const awake = () => {
      if (closed || paused_ || document.visibilityState !== "visible" || !("wakeLock" in navigator)) return;
      navigator.wakeLock.request("screen").then(
        (sentinel) => {
          if (closed) void sentinel.release();
          else lock = sentinel;
        },
        () => {},
      );
    };

    const pause = () => {
      if (closed || paused_ || !detector.current) return;
      paused_ = true;
      voice.pause();
      listen.discard();
      void detector.current.pause();
      void lock?.release();
      setPaused(true);
    };
    const microphone = async () => {
      stream = await navigator.mediaDevices.getUserMedia({
        audio: { channelCount: 1, echoCancellation: true, autoGainControl: true, noiseSuppression: true },
      });
      for (const track of stream.getAudioTracks()) {
        track.addEventListener("ended", pause);
        track.addEventListener("mute", pause);
      }
      return stream;
    };
    const returned = () => {
      if (document.visibilityState !== "visible" || paused_) return;
      const lost = !mutedNow.current && stream?.getAudioTracks().some((t) => t.readyState === "ended" || t.muted);
      if (lost) pause();
      else awake();
    };
    // Safari interrupts audio for a call or another app's sound.
    speakers.onstatechange = () => {
      if ((speakers.state as string) === "interrupted") pause();
    };
    document.addEventListener("visibilitychange", returned);
    resume.current = () => {
      if (!paused_) return;
      paused_ = false;
      setPaused(false);
      void speakers.resume().catch(() => {});
      if (!mutedNow.current) void detector.current?.start();
      awake();
    };

    MicVAD.new({
      model: "v5",
      baseAssetPath: "/vad/",
      onnxWASMBasePath: "/vad/",
      getStream: microphone,
      resumeStream: microphone,
      // A pause this long ends a turn; shorter ones are a breath inside it.
      redemptionMs: 800,
      onSpeechStart: () => {
        if (!latest.current.allowed()) return;
        utterance.current = latest.current.onUtteranceStart();
        listen.start();
      },
      onSpeechRealStart: () => { if (latest.current.allowed()) voice.speechStarted(); },
      onVADMisfire: () => listen.discard(),
      onSpeechEnd: (audio) => { if (latest.current.allowed()) void voice.heard(audio); },
      onFrameProcessed: (probabilities, frame) => {
        if (!latest.current.allowed()) return;
        listen.frame(frame);
        setLevel(probabilities.isSpeech);
      },
    }).then(
      (vad) => {
        if (closed) return void vad.destroy();
        detector.current = vad;
        if (incognitoAtStart.current) incognitoCue();
        setStatus("listening");
        awake();
      },
      (error) => {
        if (closed) return;
        const name = error instanceof DOMException ? error.name : "";
        latest.current.onError(
          name === "NotAllowedError"
            ? "Covalent can't use the microphone. Allow it in this site's browser settings."
            : `Voice mode could not start: ${describe(error)}`,
        );
        latest.current.onClose();
      },
    );
    return () => {
      closed = true;
      document.removeEventListener("visibilitychange", returned);
      void lock?.release();
      voice.close();
      listen.close();
      void detector.current?.destroy();
      detector.current = null;
      void speakers.close();
    };
  }, []);

  const toggleMute = () => {
    const vad = detector.current;
    if (!vad) return;
    if (muted) void vad.start();
    else {
      void vad.pause();
      listening.current?.discard();
    }
    setMuted(!muted);
    setLevel(0);
  };

  const busy = !paused && (status === "thinking" || status === "speaking");
  const scale = status === "listening" && !muted && !paused ? 1 + level * 0.18 : 1;
  const text = label(status, muted, searching, paused);
  return (
    <div className={`voice ${incognito ? "incognito" : ""}`} role="region" aria-label={incognito ? "Voice mode, incognito" : "Voice mode"}>
      {incognito && (
        <p className="voice-incognito">
          <IncognitoIcon size={14} />
          <span>Incognito · not saved · say “end incognito” to end it</span>
        </p>
      )}
      <button
        className={`voice-orb ${status} ${muted || paused ? "muted" : ""}`}
        style={{ transform: `scale(${scale})` }}
        onClick={() => (paused ? resume.current() : busy && loop.current?.interrupt())}
        aria-label={paused ? "Resume voice mode" : busy ? "Interrupt" : text}
        disabled={!busy && !paused}
      />
      <p className="voice-status" role="status">
        {text}
      </p>
      <div className="voice-controls">
        <button
          className={`voice-button ${muted ? "active" : ""}`}
          onClick={toggleMute}
          disabled={status === "starting" || paused}
          aria-label={muted ? "Unmute" : "Mute"}
          title={muted ? "Unmute" : "Mute"}
        >
          {muted ? <MicOffIcon /> : <MicIcon />}
        </button>
        <button className="voice-button end" onClick={onClose} aria-label="End voice mode" title="End voice mode">
          <CloseIcon />
        </button>
      </div>
    </div>
  );
}
