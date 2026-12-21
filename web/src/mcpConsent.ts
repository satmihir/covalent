import type { ApprovalRef } from "./api.ts";

export type McpReview = {
  approval: ApprovalRef;
  call_id: string;
  server: string;
  endpoint: string;
  auth_mode: "anonymous" | "bearer";
  tool: string;
  revision: string;
  arguments_json: string;
};

export type McpDecision = "allow_once" | "deny";
export type McpDecisionRequest = { readonly request_id: string; readonly approval: ApprovalRef; readonly decision: McpDecision };

const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);
const text = (value: unknown): value is string => typeof value === "string" && value.length > 0;
const keys = (value: Record<string, unknown>, count: number) => Object.keys(value).length === count;

function validRef(value: unknown): value is ApprovalRef {
  return record(value) && keys(value, 3) && text(value.approval_id) && typeof value.deadline_at_ms === "number" &&
    Number.isSafeInteger(value.deadline_at_ms) && value.deadline_at_ms > 0 && record(value.run) && keys(value.run, 2) &&
    text(value.run.run_id) && record(value.run.session) && keys(value.run.session, 2) &&
    text(value.run.session.session_id) && text(value.run.session.instance_id);
}

function sameRef(a: ApprovalRef, b: ApprovalRef): boolean {
  return a.approval_id === b.approval_id && a.deadline_at_ms === b.deadline_at_ms && a.run.run_id === b.run.run_id &&
    a.run.session.session_id === b.run.session.session_id && a.run.session.instance_id === b.run.session.instance_id;
}

function sameReview(a: McpReview, b: McpReview): boolean {
  return sameRef(a.approval, b.approval) && a.call_id === b.call_id && a.server === b.server && a.endpoint === b.endpoint &&
    a.auth_mode === b.auth_mode && a.tool === b.tool && a.revision === b.revision && a.arguments_json === b.arguments_json;
}

function reviewFrom(data: unknown, chatId: string, previous: McpReview | null): McpReview | null {
  if (!record(data)) throw new Error("Invalid MCP review");
  const value = data.pending;
  if (value === null) return null;
  if (!record(value) || !validRef(value.approval) || value.approval.run.session.session_id !== chatId ||
      !text(value.call_id) || !text(value.server) || !text(value.endpoint) || !text(value.tool) || !text(value.revision) ||
      (value.auth_mode !== "anonymous" && value.auth_mode !== "bearer") || !text(value.arguments_json)) {
    throw new Error("Incomplete MCP review");
  }
  const review = value as McpReview;
  if (previous && sameRef(previous.approval, review.approval)) {
    if (!sameReview(previous, review)) throw new Error("MCP review changed without a new reference");
    return previous;
  }
  // Parse only to reject a malformed or incomplete object. The display always uses the original
  // string, including its numeric spellings and every JSON escape.
  if (!record(JSON.parse(review.arguments_json))) throw new Error("Invalid MCP arguments");
  return review;
}

/** Display as inert text, without decoding existing JSON escapes. Escape format characters
 *  (including bidi controls), C0/C1 controls and Unicode line/paragraph separators. */
export function escapeReviewText(value: string): string {
  return value.replace(/[\p{Cc}\p{Cf}\u2028\u2029]/gu, (char) => char.split("").map((unit) =>
    `\\u${unit.charCodeAt(0).toString(16).padStart(4, "0")}`).join(""));
}

type Attempt = { request: McpDecisionRequest; phase: "posting" | "retry" | "closed" };
export type McpConsentView = {
  review: McpReview | null;
  blocked: boolean;
  checking: boolean;
  error: string | null;
  attempt: Attempt | null;
};

export const emptyConsent: McpConsentView = { review: null, blocked: false, checking: false, error: null, attempt: null };

export function canDecide(view: McpConsentView, now = Date.now()): boolean {
  return !!view.review && !view.checking && !view.attempt && now < view.review.approval.deadline_at_ms;
}

export function canRetryDecision(view: McpConsentView, now = Date.now()): boolean {
  return !view.checking && view.attempt?.phase === "retry" && now < view.attempt.request.approval.deadline_at_ms;
}

type Dependencies = {
  get: (chatId: string, signal: AbortSignal) => Promise<unknown>;
  post: (chatId: string, attempt: McpDecisionRequest, signal: AbortSignal) => Promise<unknown>;
  rejected: (error: unknown) => boolean;
  publish: (view: McpConsentView) => void;
};

/** Reconcile one active chat, never retaining reviews for navigation history. A GET is the
 *  only source of a review. Invalidation supersedes any GET already in flight. */
export class McpConsentState {
  private deps: Dependencies;
  private scope: { chatId: string; terminal: Set<string>; cancelling: Set<string> } | null = null;
  private read: AbortController | null = null;
  private write: AbortController | null = null;
  private expiry: ReturnType<typeof setTimeout> | undefined;
  view = emptyConsent;

  constructor(deps: Dependencies) { this.deps = deps; }

  select(chatId: string | null) {
    this.scope = chatId ? { chatId, terminal: new Set(), cancelling: new Set() } : null;
    this.invalidate();
    this.update(emptyConsent);
  }

  private invalidate() {
    this.read?.abort();
    this.read = null;
  }

  private update(next: McpConsentView) {
    if (this.view === next) return;
    if (this.view.attempt?.request !== next.attempt?.request) this.write?.abort();
    const deadline = (view: McpConsentView) => (view.review?.approval ?? view.attempt?.request.approval)?.deadline_at_ms;
    const nextDeadline = deadline(next);
    if (deadline(this.view) !== nextDeadline) {
      clearTimeout(this.expiry);
      if (nextDeadline !== undefined) {
        this.expiry = setTimeout(() => {
          this.invalidate();
          this.update(emptyConsent);
          void this.refresh();
        }, Math.min(2_147_483_647, nextDeadline - Date.now()));
      }
    }
    this.view = next;
    this.deps.publish(next);
  }

  end(runId: string) {
    if (!this.scope || this.scope.terminal.has(runId)) return;
    this.scope.terminal.add(runId);
    this.scope.cancelling.delete(runId);
    this.discardRun(runId);
  }

  beginCancel(runId: string) {
    if (!this.scope) return;
    this.scope.cancelling.add(runId);
    this.discardRun(runId);
  }

  resume(runId: string) { this.scope?.cancelling.delete(runId); }

  private discardRun(runId: string) {
    const activeRun = (this.view.review?.approval ?? this.view.attempt?.request.approval)?.run.run_id;
    if (!activeRun || activeRun === runId) {
      this.invalidate();
      this.update(emptyConsent);
    }
  }

  /** Hints and reconnects disable a currently visible decision until a fresh GET arrives.
   *  A positive hint also blocks voice immediately, without waiting for its details. */
  async refresh(invalidate = false, pendingHint = false) {
    const scope = this.scope;
    if (!scope) return;
    if (invalidate) {
      this.invalidate();
      if (pendingHint || this.view.blocked || this.view.attempt) {
        this.update({ ...this.view, blocked: pendingHint || this.view.blocked, checking: true });
      }
    }
    if (this.read) return;
    const read = new AbortController();
    this.read = read;
    const timeout = setTimeout(() => read.abort(), 5000);
    let hasReview = false;
    try {
      const data = await this.deps.get(scope.chatId, read.signal);
      if (this.read !== read) return;
      hasReview = record(data) && !!data.pending;
      const { review: previous, attempt, error } = this.view;
      const review = reviewFrom(data, scope.chatId, previous);
      const now = Date.now();
      const live = (approval: ApprovalRef) => now < approval.deadline_at_ms &&
        !scope.terminal.has(approval.run.run_id) && !scope.cancelling.has(approval.run.run_id);
      if (review && live(review.approval)) {
        const keepAttempt = attempt && sameRef(attempt.request.approval, review.approval);
        if (previous !== review || this.view.checking) {
          this.update({ review, blocked: true, checking: false, attempt: keepAttempt ? attempt : null, error: keepAttempt ? error : null });
        }
      } else if (!review && attempt && attempt.phase !== "closed" && live(attempt.request.approval)) {
        // The original decision may have reached the guard. Withdraw the details but offer
        // only the same receipt request until a new approval, deadline, or terminal reply.
        this.update({ ...emptyConsent, attempt, error });
      } else {
        this.update(emptyConsent);
      }
    } catch {
      // A passive polling failure with nothing pending need not show an error. A hinted or
      // visible approval is unavailable until we can verify the full review again.
      if (this.read === read && (this.view.blocked || hasReview || this.view.attempt)) {
        this.update({ ...this.view, blocked: this.view.blocked || hasReview, checking: true,
          error: "Could not verify the MCP review. Checking again…" });
      }
    } finally {
      clearTimeout(timeout);
      if (this.read === read) this.read = null;
    }
  }

  async decide(review: McpReview, decision: McpDecision) {
    if (this.view.review !== review || !canDecide(this.view)) return;
    await this.submit({ request_id: crypto.randomUUID(), approval: review.approval, decision });
  }

  async retry(attempt: Attempt) {
    if (this.view.attempt !== attempt || !canRetryDecision(this.view)) return;
    await this.submit(attempt.request);
  }

  private async submit(request: McpDecisionRequest) {
    const scope = this.scope;
    if (!scope) return;
    this.invalidate();
    const attempt: Attempt = { request, phase: "posting" };
    this.update({ ...this.view, error: null, attempt });
    const current = () => this.scope === scope && this.view.attempt === attempt;
    const abort = new AbortController();
    this.write = abort;
    const timeout = setTimeout(() => abort.abort(), 10000);
    try {
      const data = await this.deps.post(scope.chatId, request, abort.signal);
      if (!current()) return;
      const receipt = record(data) && data.receipt;
      if (!record(receipt) || receipt.request_id !== request.request_id || receipt.decision !== request.decision ||
          !validRef(receipt.approval) || !sameRef(receipt.approval, request.approval)) throw new Error("MCP receipt did not match");
      this.invalidate();
      this.update(emptyConsent);
    } catch (error) {
      if (!current()) return;
      const rejected = this.deps.rejected(error);
      this.update({ ...this.view, checking: true, attempt: { request, phase: rejected ? "closed" : "retry" },
        error: rejected ? "The server did not accept this decision." : null });
    } finally {
      clearTimeout(timeout);
      if (this.write === abort) this.write = null;
    }
    void this.refresh(true);
  }
}
