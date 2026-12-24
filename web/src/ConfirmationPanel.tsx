import { useId, useRef } from "react";
import type { ConfirmationAttempt, ConfirmationValue, ConversationWidget } from "./confirmation";
import { WidgetForm } from "./WidgetForm";

type Props = {
  widget: ConversationWidget;
  draftKey: string;
  drafts: Map<string, Record<string, string | string[]>>;
  disabledReason?: string;
  attempt?: ConfirmationAttempt;
  onAnswer: (value: ConfirmationValue) => void;
  onCheck: () => void;
};

/** A conversation answer, deliberately separate from workspace permission UI. */
export function ConfirmationPanel({ widget, draftKey, drafts, disabledReason, attempt, onAnswer, onCheck }: Props) {
  const id = useId();
  const status = useRef<HTMLParagraphElement>(null);
  const pending = widget.state === "pending";
  const sending = attempt?.state === "sending" || widget.state === "submitting";
  const disabled = !pending || !!disabledReason || !!attempt;
  const text = widget.state === "resolved" ? (widget.type === "widget" ? "Answer submitted." : `Answered ${widget.response?.value === "yes" ? "Yes" : "No"}`)
    : widget.state === "stale" ? "This question is no longer active."
    : widget.state === "unresolved" ? "Your answer may have been sent. Check the conversation before trying again."
    : sending ? "Sending answer…"
    : attempt?.state === "checking" ? "Your answer may have been sent. Check its status before trying again."
    : disabledReason || (widget.type === "widget" ? "Complete every field, or reply using its field ID or label." : "You can also reply Yes or No.");
  return (
    <section className="confirmation">
      <p className="confirmation-prompt" id={`${id}-prompt`}>{widget.type === "widget" ? widget.spec.spoken : widget.prompt}</p>
      {widget.type === "widget" ? <WidgetForm key={widget.id} widget={widget} draftKey={draftKey} drafts={drafts} disabled={disabled} promptId={`${id}-prompt`} statusId={`${id}-status`} status={status} onAnswer={onAnswer} /> : <div role="group" aria-labelledby={`${id}-prompt`} aria-describedby={`${id}-status${attempt?.error ? ` ${id}-error` : ""}`}>
        {(["yes", "no"] as const).map((value) => (
          <button type="button" key={value} aria-pressed={widget.response?.value === value} disabled={disabled} onClick={(event) => {
            // A local keyboard action retains a focus destination when its button disables.
            if (event.detail === 0) status.current?.focus({ preventScroll: true });
            onAnswer(value);
          }}>{value === "yes" ? "Yes" : "No"}</button>
        ))}
      </div>}
      <p id={`${id}-status`} ref={status} className="confirmation-status" role="status" tabIndex={-1}>{text}</p>
      {attempt?.error && <p id={`${id}-error`} className="confirmation-error">{attempt.error}</p>}
      {pending && !disabledReason && attempt?.state === "retry" && (
        <button type="button" onClick={() => onAnswer(attempt.value)}>Retry same answer</button>
      )}
      {pending && attempt?.state === "checking" && <button type="button" onClick={onCheck}>Check answer status</button>}
    </section>
  );
}
