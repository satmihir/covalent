import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, describe } from "./api";
import { named } from "./attachments";
import { trimConversationText } from "./confirmation";
import { record, type Recording } from "./audio";
import { kind, size } from "./fileView";
import { ArrowUpIcon, CloseIcon, MicIcon, PaperclipIcon, StopIcon, VoiceIcon } from "./icons";

type Props = {
  value: string;
  running: boolean;
  sendDisabled: boolean;
  descriptionId?: string;
  focusKey: string;
  /** visit changes when another chat is opened, but not when a new chat gets its ID. */
  visit: number;
  onChange: (value: string) => void;
  /** Append completed dictation to the chat in which it was recorded. */
  onTranscript: (text: string, binding: { chatId: string | null; id: string | null } | null) => void;
  onSend: (text: string) => void;
  /** files are the attachments waiting to be sent, or null where the chat cannot take files. */
  files: File[] | null;
  onAttach: (files: File[]) => void;
  onRemove: (file: File) => void;
  onStop: () => void;
  /** voice shows the dictation button, and the voice mode button while the draft is empty. */
  voice: boolean;
  onVoiceMode: () => void;
  onError: (text: string) => void;
  onDictationStart?: () => { chatId: string | null; id: string | null };
  onDictating?: (active: boolean) => void;
};

type Dictation = "idle" | "starting" | "recording" | "transcribing";

/** MicrophoneError explains a refused or missing microphone in words a person can act on. */
function microphoneError(error: unknown): string {
  const name = error instanceof DOMException ? error.name : "";
  if (name === "NotAllowedError") return "Covalent can't use the microphone. Allow it in this site's browser settings.";
  if (name === "NotFoundError") return "No microphone was found.";
  return describe(error);
}

/** Chip shows one waiting attachment: a thumbnail for a picture, otherwise its name and size. */
function Chip({ file, onRemove }: { file: File; onRemove: () => void }) {
  const [thumbnail, setThumbnail] = useState<string | null>(null);
  useEffect(() => {
    if (kind(file.name, file.size) !== "picture") return;
    const url = URL.createObjectURL(file);
    setThumbnail(url);
    return () => URL.revokeObjectURL(url);
  }, [file]);
  return (
    <div className="chip" title={file.name}>
      {thumbnail ? <img src={thumbnail} alt="" /> : <span className="chip-name">{file.name}</span>}
      {!thumbnail && <span className="chip-size">{size(file.size)}</span>}
      <button type="button" onClick={onRemove} aria-label={`Remove ${file.name}`} title="Remove">
        <CloseIcon />
      </button>
    </div>
  );
}

export function Composer({
  value,
  running,
  sendDisabled,
  descriptionId,
  focusKey,
  visit,
  onChange,
  onTranscript,
  onSend,
  files,
  onAttach,
  onRemove,
  voice,
  onVoiceMode,
  onError,
  onStop,
  onDictationStart,
  onDictating,
}: Props) {
  const input = useRef<HTMLTextAreaElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  const attached = files?.length ?? 0;
  const empty = trimConversationText(value) === "" && attached === 0;
  const [dictation, setDictation] = useState<Dictation>("idle");
  const recording = useRef<Recording | null>(null);
  const binding = useRef<{ chatId: string | null; id: string | null } | null>(null);
  const generation = useRef(0);
  // A recording belongs to one chat. Cancel it on navigation, including a microphone
  // request that resolves after the old chat has already been left.
  useLayoutEffect(() => {
    generation.current++;
    setDictation("idle");
    return () => {
      generation.current++;
      if (recording.current) {
        recording.current.cancel();
        recording.current = null;
        onError("Dictation was canceled when you left the chat.");
      }
    };
  }, [visit]);
  useEffect(() => { onDictating?.(dictation !== "idle"); }, [dictation, onDictating]);
  useEffect(() => () => onDictating?.(false), [onDictating]);

  const dictate = async () => {
    const turn = generation.current;
    if (dictation === "recording" && recording.current) {
      const capture = recording.current;
      const capturedBinding = binding.current;
      recording.current = null;
      setDictation("transcribing");
      try {
        const text = await api.transcribe(await capture.stop());
        if (text) onTranscript(text, capturedBinding);
      } catch (error) {
        onError(turn === generation.current ? describe(error) : `Dictation in another chat failed: ${describe(error)}`);
      } finally {
        if (turn === generation.current) {
          setDictation("idle");
          input.current?.focus();
        }
      }
      return;
    }
    if (dictation !== "idle") return;
    binding.current = onDictationStart?.() ?? null;
    setDictation("starting");
    try {
      const capture = await record();
      if (turn !== generation.current) return capture.cancel();
      recording.current = capture;
      setDictation("recording");
    } catch (error) {
      if (turn !== generation.current) return;
      setDictation("idle");
      onError(microphoneError(error));
    }
  };

  // Grow with the text up to the CSS max-height, then scroll inside. Width changes rewrap the
  // text, and the first layout can happen before the column has its final width.
  useLayoutEffect(() => {
    const el = input.current;
    if (!el) return;
    const fit = () => {
      el.style.height = "auto";
      el.style.height = `${el.scrollHeight}px`;
    };
    fit();
    let width = el.clientWidth;
    const observer = new ResizeObserver(() => {
      if (el.clientWidth !== width) {
        width = el.clientWidth;
        fit();
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [value]);

  useEffect(() => {
    input.current?.focus();
  }, [focusKey]);

  const submit = () => {
    if (!empty && !running && !sendDisabled) onSend(trimConversationText(value));
  };

  return (
    <form
      className={`composer ${attached ? "with-files" : ""}`}
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      {files && attached > 0 && (
        <div className="chips">
          {files.map((file) => (
            <Chip key={`${file.name}:${file.size}:${file.lastModified}`} file={file} onRemove={() => onRemove(file)} />
          ))}
        </div>
      )}
      {files && (
        <>
          <button type="button" className="attach-button" onClick={() => picker.current?.click()} aria-label="Attach files" title="Attach files">
            <PaperclipIcon />
          </button>
          <input
            ref={picker}
            type="file"
            multiple
            hidden
            onChange={(e) => {
              onAttach([...(e.target.files ?? [])]);
              e.target.value = "";
            }}
          />
        </>
      )}
      <textarea
        ref={input}
        rows={1}
        value={value}
        placeholder="Message Covalent"
        aria-label="Message"
        aria-describedby={descriptionId}
        onChange={(e) => onChange(e.target.value)}
        onPaste={(e) => {
          // Pasted files attach; pasted text goes into the message as usual.
          const pasted = [...e.clipboardData.files];
          if (!files || pasted.length === 0) return;
          e.preventDefault();
          onAttach(pasted.map((file) => named(file, new Date())));
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault();
            submit();
          }
        }}
      />
      {voice && (
        <button
          type="button"
          className={`mic-button ${dictation}`}
          onClick={() => void dictate()}
          disabled={dictation === "starting" || dictation === "transcribing"}
          aria-label={dictation === "recording" ? "Stop dictating" : "Dictate"}
          title={dictation === "recording" ? "Stop dictating" : dictation === "transcribing" ? "Transcribing…" : "Dictate"}
        >
          {dictation === "recording" ? <StopIcon /> : dictation === "transcribing" ? <span className="spinner" /> : <MicIcon />}
        </button>
      )}
      {running ? (
        <button type="button" className="send-button" onClick={onStop} aria-label="Stop reply" title="Stop">
          <StopIcon />
        </button>
      ) : voice && empty && dictation === "idle" ? (
        <button type="button" className="send-button" onClick={onVoiceMode} disabled={sendDisabled} aria-label="Start voice mode" title="Voice mode">
          <VoiceIcon />
        </button>
      ) : (
        <button type="submit" className="send-button" disabled={empty || sendDisabled} aria-label="Send message" title="Send">
          <ArrowUpIcon />
        </button>
      )}
    </form>
  );
}
