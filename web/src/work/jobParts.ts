import type { HistoryLine } from "../api";

export type SteerAttempt = { text: string; requestId: string };
/** A retry with identical text is the same delivery, not a second instruction. */
export function steerAttempt(previous: SteerAttempt | null, text: string, newId: () => string): SteerAttempt {
  return previous?.text === text ? previous : { text, requestId: newId() };
}

export function orderedHistory(lines: HistoryLine[]): HistoryLine[] {
  return [...lines].sort((a, b) => a.at_ms - b.at_ms);
}

export function historyTime(atMs: number, nowMs: number): string {
  const date = new Date(atMs);
  const now = new Date(nowMs);
  const today = date.getFullYear() === now.getFullYear() && date.getMonth() === now.getMonth() && date.getDate() === now.getDate();
  return date.toLocaleString(undefined, today ? { hour: "numeric", minute: "2-digit" } :
    { year: "numeric", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
}

export function patchKind(line: string): "added" | "removed" | "context" {
  return line.startsWith("+") ? "added" : line.startsWith("-") ? "removed" : "context";
}

/** A generic completion note adds nothing when the result already says what happened. */
export function usefulNote(note: string, result: string): boolean {
  const trimmed = note.trim();
  return !!trimmed && trimmed.toLocaleLowerCase() !== result.trim().toLocaleLowerCase() &&
    !/^(?:(?:all|task|job|work)\s+)?(?:done|finished|complete|completed)[.!\s]*$/i.test(trimmed);
}
