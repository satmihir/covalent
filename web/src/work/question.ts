import type { Question } from "../api";

/** The server stores the chosen label for options and the owner's words otherwise. */
export function answerSummary(question: Question): string | null {
  if (question.state !== "answered" || question.answer == null) return null;
  return question.options.some(option => option.label === question.answer)
    ? `You chose ${question.answer}`
    : `You said: ${question.answer}`;
}

/** A terminal event is newer than a POST response; an open prop may precede it. */
export function shownQuestion(current: Question, response: Question | null): Question {
  return current.state === "open" && response?.id === current.id && response.state === "answered"
    ? response : current;
}
