import { test } from "node:test";
import { strict as assert } from "node:assert";
import type { Question } from "./api.ts";
import { answerSummary, shownQuestion } from "./work/question.ts";

const open: Question = { id: "q1", text: "Choose", options: [{ label: "One", cost: null }, { label: "Two", cost: "More memory" }], state: "open", answer: null, asked_at_ms: 1, answered_at_ms: null };
const answered: Question = { ...open, state: "answered", answer: "One", answered_at_ms: 2 };

test("answers distinguish exact option labels from own words", () => {
  assert.equal(answerSummary(open), null);
  assert.equal(answerSummary(answered), "You chose One");
  assert.equal(answerSummary({ ...answered, answer: "Do something else" }), "You said: Do something else");
  assert.equal(answerSummary({ ...answered, answer: "one" }), "You said: one");
  assert.equal(answerSummary({ ...answered, answer: null }), null);
});

test("a response bridges an old open prop, never a newer terminal event or different question", () => {
  assert.equal(shownQuestion(open, answered), answered);
  const withdrawn: Question = { ...open, state: "withdrawn" };
  assert.equal(shownQuestion(withdrawn, answered), withdrawn);
  const newer = { ...open, id: "q2" };
  assert.equal(shownQuestion(newer, answered), newer);
  assert.equal(shownQuestion(open, open), open);
  assert.equal(shownQuestion(open, null), open);
});
