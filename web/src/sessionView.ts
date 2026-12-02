import type { Action, SessionEvent, SessionView } from "./api";

/** sessionPath reads the coding Session a `/s/<id>` page shows: exactly 16 lowercase hex
 *  characters, as re:agent names Sessions. Anything else is not a live session view. */
export function sessionPath(pathname: string): string | null {
  return /^\/s\/([0-9a-f]{16})\/?$/.exec(pathname)?.[1] ?? null;
}

/** apply folds one event from a live session view into the view it describes. A snapshot
 *  replaces everything; any other event older than the view it would change is skipped, so a
 *  tab that was handed a fresh snapshot never applies a change twice. */
export function apply(view: SessionView | null, event: SessionEvent): SessionView | null {
  if (event.type === "snapshot") return event.view;
  if (!view || event.seq <= view.seq) return view;
  const next = { ...view, seq: event.seq };
  switch (event.type) {
    case "rows": {
      const rows = [...view.rows];
      for (const row of event.rows) {
        const at = rows.findIndex((r) => r.key === row.key);
        if (at >= 0) rows[at] = row;
        else rows.push(row);
      }
      return { ...next, rows: rows.slice(-200) };
    }
    case "preview":
      if (view.run?.run_id !== event.run_id) return next;
      return { ...next, preview: (event.restarted ? "" : view.preview) + event.text };
    case "status":
      return { ...next, state: event.state, run: event.run, preview: event.preview, consent: event.consent, approvals: event.approvals };
    case "resolved":
      return { ...next, resolved: event.resolved, consent: event.consent };
    case "approvals":
      return { ...next, approvals: event.approvals };
  }
}

/** activityText says what a working Run is doing, in words. */
export function activityText(activity: string): string {
  switch (activity) {
    case "workspace_consent":
      return "Waiting for your answer";
    case "model":
      return "Thinking";
    case "tool":
    case "accepted":
      return "Using a tool";
    case "compaction":
      return "Summarizing earlier work";
    default:
      return "Working";
  }
}

export type Answer = { approvalId: string; decision: "allow" | "deny" };

/** resolvedText says how a workspace request ended, as re:agent reported it, and whether it
 *  was this tab's own answer or one given elsewhere. */
export function resolvedText(state: string, approvalId: string, mine: Answer | null): string {
  const here = mine?.approvalId === approvalId;
  const answered = (verb: string, decision: Answer["decision"]) =>
    here && mine?.decision === decision ? verb : `${verb} in another view`;
  switch (state) {
    case "allowed":
      return `${answered("Allowed", "allow")}. The agent checks the folder again before using it.`;
    case "denied":
      return `${answered("Denied", "deny")}.`;
    case "timed_out":
      return "The request timed out before anyone answered.";
    case "cancelled":
      return "The request ended with its turn.";
    default:
      return "The request was withdrawn: the session lost its view or is closing.";
  }
}

/** answerError explains why re:agent refused an answer, without claiming what happened. */
export function answerError(code: string, message: string): string {
  switch (code) {
    case "conflict":
      return "Not applied: the request was already answered, or a newer one replaced it.";
    case "not_found":
      return "Not applied: the request is no longer pending.";
    case "expired":
      return "Not applied: the request timed out.";
    case "cancelled":
      return "Not applied: the request ended with its turn.";
    case "no_owner":
      return "Not applied: this view no longer holds the session's approvals.";
    default:
      return message;
  }
}

/** remaining says how long until a deadline, rounded to what a person reads at a glance. */
export function remaining(deadlineMs: number, nowMs: number): string {
  const seconds = Math.max(0, Math.ceil((deadlineMs - nowMs) / 1000));
  if (seconds >= 60) return `${Math.ceil(seconds / 60)} min left`;
  return `${seconds} s left`;
}

/** liveSessions lists the distinct re:agent sessions a reply's tool calls reached, in order,
 *  each with its link's accessible name, which names the session when there are several. */
export function liveSessions(actions: Action[]): { id: string; label: string }[] {
  const seen = new Map<string, string>();
  for (const action of actions) {
    if (action.session && !seen.has(action.session)) seen.set(action.session, action.target ?? action.session);
  }
  const several = seen.size > 1;
  return [...seen].map(([id, name]) => ({
    id,
    label: several ? `Open live session view for ${name}` : "Open live session view",
  }));
}
