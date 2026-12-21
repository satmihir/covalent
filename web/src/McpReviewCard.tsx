import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { canDecide, canRetryDecision, escapeReviewText, type McpConsentView, type McpDecision, type McpReview } from "./mcpConsent";

type RetryProps = {
  view: McpConsentView;
  onRetry: (attempt: NonNullable<McpConsentView["attempt"]>) => void;
};

// A held Enter or Space from the composer must not turn into a decision on focus transfer.
// Space remains the keyboard activation gesture, and native/assistive clicks still work.
function useDecisionKeys() {
  const spaceTarget = useRef<HTMLButtonElement | null>(null);
  return {
    onKeyDown(event: KeyboardEvent<HTMLButtonElement>) {
      if (event.key === "Enter" || (event.key === " " && (event.repeat || event.nativeEvent.isComposing))) {
        event.preventDefault();
      } else if (event.key === " ") {
        spaceTarget.current = event.currentTarget;
      }
    },
    onKeyUp(event: KeyboardEvent<HTMLButtonElement>) {
      if (event.key !== " ") return;
      if (spaceTarget.current !== event.currentTarget) event.preventDefault();
      spaceTarget.current = null;
    },
    onBlur() { spaceTarget.current = null; },
  };
}

export function McpDecisionStatus({ view, onRetry }: RetryProps) {
  const keys = useDecisionKeys();
  const { attempt, checking, error } = view;
  const text = error ?? (checking ? "Checking MCP approval…" : attempt?.phase === "posting" ? "Sending decision…"
    : attempt?.phase === "retry" ? "The decision could not be confirmed. You can only resend the same decision." : null);
  return (
    <>
      {text && <p role="status">{text}</p>}
      {attempt?.phase === "retry" && (
        <button type="button" disabled={!canRetryDecision(view)} {...keys} onClick={() => onRetry(attempt)}>Retry decision</button>
      )}
    </>
  );
}

export function McpReviewCard({ view, review, onDecision, onRetry }: RetryProps & {
  review: McpReview;
  onDecision: (review: McpReview, decision: McpDecision) => void;
}) {
  const title = useId();
  const deny = useRef<HTMLButtonElement>(null);
  const focusGiven = useRef(false);
  const keys = useDecisionKeys();
  const [now, setNow] = useState(Date.now);
  const enabled = canDecide(view, now);
  const seconds = Math.max(0, Math.ceil((review.approval.deadline_at_ms - now) / 1000));
  const args = useMemo(() => escapeReviewText(review.arguments_json), [review.arguments_json]);

  useEffect(() => {
    // The composer may just have remounted after exiting voice. Focus Deny after the
    // composer's own focus effect, never Allow once and never a form's default submit.
    if (!enabled || focusGiven.current) return;
    let frame = 0;
    const focus = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        if (document.visibilityState === "visible" && !focusGiven.current && deny.current && !deny.current.disabled) {
          deny.current.focus();
          focusGiven.current = true;
        }
      });
    };
    focus();
    document.addEventListener("visibilitychange", focus);
    return () => {
      cancelAnimationFrame(frame);
      document.removeEventListener("visibilitychange", focus);
    };
  }, [enabled]);

  useEffect(() => {
    const tick = () => setNow(Date.now());
    const clock = window.setInterval(tick, 1000);
    document.addEventListener("visibilitychange", tick);
    return () => {
      clearInterval(clock);
      document.removeEventListener("visibilitychange", tick);
    };
  }, []);
  const button = (decision: McpDecision, label: string) => (
    <button
      ref={decision === "deny" ? deny : undefined}
      type="button"
      disabled={!enabled}
      {...keys}
      onClick={() => onDecision(review, decision)}
    >{label}</button>
  );

  return (
    <section className="mcp-review" aria-labelledby={title}>
      <h3 id={title}>Approve an MCP tool call?</h3>
      <p>Allow once sends these arguments to the selected server for this call only. Any signed-in device can decide.</p>
      <dl>
        <dt>Server</dt><dd dir="ltr">{escapeReviewText(review.server)}</dd>
        <dt>Endpoint</dt><dd dir="ltr">{escapeReviewText(review.endpoint)}</dd>
        <dt>Authentication</dt><dd>{review.auth_mode}</dd>
        <dt>Tool</dt><dd dir="ltr">{escapeReviewText(review.tool)}</dd>
      </dl>
      <p>Arguments (JSON)</p>
      <pre tabIndex={0} aria-label="MCP tool arguments" dir="ltr">{args}</pre>
      <p>{seconds > 0 ? `Time remaining: ${seconds}s` : "Review expired."}</p>
      <div className="mcp-decisions" role="group" aria-label="Tool call decision (use Space to activate a focused button)">
        {button("deny", "Deny")}
        {button("allow_once", "Allow once")}
      </div>
      <McpDecisionStatus view={view} onRetry={onRetry} />
    </section>
  );
}
