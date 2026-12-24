import assert from "node:assert/strict";
import { test } from "node:test";
import type { Message } from "./api.ts";
import { boundAnswerValue, shouldBindAnswer, confirmation, isConfirmationAnswer, mergeMessage, pendingConfirmation, type GenericWidget } from "./confirmation.ts";
import { equalWidgetData, normalizeWidget, widgetDefaults, widgetFallback, legacyWidgetFallback, widgetSpec, widgetValue, type WidgetComponent, type WidgetSpec } from "./widget.ts";

const choices = [{ value: "short", label: "Short" }, { value: "long", label: "Long" }];
const field: WidgetComponent = { type: "single_choice", id: "length", label: "Length", options: choices };
const spec = (components: WidgetComponent[] = [field]): WidgetSpec => ({ spoken: "Choose a format.", components });
const widget = (changes: Partial<GenericWidget> = {}): GenericWidget => ({
  type: "widget", version: 1, id: "question", revision: 1, prompt: "Choose a format.\nLength: Short or Long.",
  spec: spec(), state: "pending", response: null, reason: null, ...changes,
});
const message = (value = widget()): Message => ({
  id: "assistant", chat_id: "chat", role: "assistant", text: value.prompt, status: "complete", reason: null,
  created_at_ms: 1, sources: [], images: [], activity: [], attachments: [], widget: value,
});
const receipt = { request_id: "request", value: { length: "short" }, source: "button" as const, user_message_id: "answer", reply_message_id: "reply" };

test("generic specs decode only the inert exact DSL and bounded trees", () => {
  assert.deepEqual(widgetSpec(spec()), spec());
  for (const invalid of [null, [], {}, { ...spec(), url: "https://example.com" }, { ...spec(), spoken: "\0" },
    { ...spec(), spoken: "é".repeat(1025) }, spec([]), spec([{ ...field, type: "html" } as never]),
    spec([{ ...field, onClick: "execute" } as never]), spec([{ ...field, id: "Upper" }]), spec([field, field]),
    spec([{ type: "text", text: "Only text" }]), spec([{ type: "text_input", id: "x", label: " " }]),
    spec([{ ...field, options: [choices[0]] }]), spec([{ ...field, options: [choices[0], { value: "other", label: "SHORT" }] }]),
    spec([{ ...field, options: [choices[0], { value: "short", label: "Other" }] }]),
    spec([{ type: "text", text: "x".repeat(1025) }, field]),
    spec(Array.from({ length: 13 }, (_, index) => ({ type: "text_input", id: `field${index}`, label: "Input" }))),
    spec([...Array.from({ length: 32 }, (): WidgetComponent => ({ type: "text", text: "x" })), field]),
    spec([{ type: "text", text: "é".repeat(512) }, { type: "text", text: "é".repeat(512) }, { type: "text", text: "é".repeat(512) }, { type: "text", text: "é".repeat(512) }, field]),
  ]) assert.equal(widgetSpec(invalid), null);
  let group: WidgetComponent = field;
  for (let index = 0; index < 3; index++) group = { type: "group", label: "Group", components: [group] };
  assert.ok(widgetSpec(spec([group])));
  assert.equal(widgetSpec(spec([{ type: "group", label: "Too deep", components: [group] }])), null);
  let hostile: unknown = field;
  for (let index = 0; index < 20000; index++) hostile = { type: "group", label: "Deep", components: [hostile] };
  assert.equal(widgetSpec({ spoken: "Question", components: [hostile] }), null);
  const cyclic: unknown[] = []; cyclic.push(cyclic);
  assert.equal(widgetSpec({ spoken: "Question", components: cyclic }), null);
});

test("all generic response fields are required, typed, bounded, and allowlisted", () => {
  const form = spec([field, { type: "multi_choice", id: "extras", label: "Extras", options: choices }, { type: "text_input", id: "name", label: "Name" }]);
  const good = { length: "short", extras: ["long"], name: "Ada" };
  assert.ok(widgetValue(form, good));
  assert.ok(widgetValue(form, { ...good, extras: [] }), "an explicit empty checkbox selection is a complete server answer");
  for (const invalid of ["yes", { ...good, other: "x" }, { ...good, length: ["short"] },
    { ...good, extras: ["long", "long"] }, { ...good, extras: ["unknown"] }, { ...good, name: " " },
    { ...good, name: "é".repeat(1025) }, { ...good, name: "x\0" }, { length: "short", extras: ["long"] }]) assert.equal(widgetValue(form, invalid), false);
  assert.ok(confirmation(widget({ state: "resolved", revision: 3, response: receipt })));
  assert.equal(confirmation(widget({ state: "resolved", response: { ...receipt, value: "yes" } })), null);
  assert.equal(confirmation({ ...widget({ state: "resolved", response: receipt }), type: "confirmation", spec: undefined }), null);
  const { spec: _, ...old } = widget({ state: "resolved", response: receipt });
  assert.equal(confirmation({ ...old, type: "confirmation" }), null, "old confirmations never accept object responses");
});

test("generic text/voice grammar is exact and complete, never a fuzzy choice", () => {
  assert.deepEqual(normalizeWidget(spec(), "\u2003SHORT!\u2003"), { length: "short" });
  for (const text of ["short please", "short or long", "short!!", "short, long", "", "\ufeffshort", "short .", "\u0085SHORT!\u0085", "short\r"]) assert.equal(normalizeWidget(spec(), text), null);
  const multi = spec([{ ...field, type: "multi_choice" }]);
  assert.deepEqual(normalizeWidget(multi, "Short, Long."), { length: ["short", "long"] });
  assert.equal(normalizeWidget(multi, "Short, short"), null);
  const text = { type: "text_input", id: "name", label: "Name" } as const;
  assert.deepEqual(normalizeWidget(spec([text]), "  Hello, world!  "), { name: "Hello, world!" });
  const form = spec([field, text]);
  assert.deepEqual(normalizeWidget(form, "Name: Ada; Length: LONG!"), { name: "Ada", length: "long" });
  for (const answer of ["Ada, long", "Name: Ada", "Name: Ada; Name: Lin", "Other: Ada; Length: Long", "Name: Ada; Length: Long;", "Name: ; Length: Long"]) assert.equal(normalizeWidget(form, answer), null);
  const ambiguous = spec([{ ...field, options: [{ value: "short", label: "Long" }, { value: "long", label: "Short" }] }]);
  assert.equal(normalizeWidget(ambiguous, "Short"), null, "a value and another label cannot be disambiguated");
  assert.deepEqual(boundAnswerValue([message()], "question", "Short"), { length: "short" });
  assert.equal(boundAnswerValue([message()], "question", "Short", 1), null);
  assert.equal(boundAnswerValue([message()], "question", "Yes"), null);
});

test("generic snapshots compare spec and object receipts deeply and preserve durable terminal state", () => {
  const original = message();
  assert.equal(pendingConfirmation([original]), "question");
  assert.equal(mergeMessage(original, structuredClone(original)).widgetConflict, undefined);
  assert.equal(mergeMessage(original, message(widget({ spec: spec([{ ...field, label: "Changed" }]) }))).widgetConflict, true);
  const resolved = message(widget({ state: "resolved", revision: 3, response: receipt }));
  assert.equal(mergeMessage(resolved, structuredClone(resolved)).widgetConflict, undefined);
  assert.equal(mergeMessage(resolved, message(widget({ state: "resolved", revision: 3, response: { ...receipt, value: { length: "long" } } }))).widgetConflict, true);
  assert.deepEqual(mergeMessage(resolved, original).widget, resolved.widget);
  assert.equal(mergeMessage(resolved, message(widget({ revision: 4 }))).widgetConflict, true);
  assert.equal(pendingConfirmation([resolved]), null);
  assert.equal(isConfirmationAnswer({ ...original, id: "answer", role: "user", widget: undefined }, [resolved]), true);
  assert.ok(equalWidgetData({ x: "a", y: ["b"] }, { y: ["b"], x: "a" }));
  assert.equal(equalWidgetData({ x: ["a", "b"] }, { x: ["b", "a"] }), false);
});


test("ambiguous option values are rejected while exact punctuated labels retain their meaning", () => {
  const aliases = spec([{ ...field, options: [{ value: "short", label: "Long" }, { value: "long", label: "Short" }] }]);
  assert.equal(normalizeWidget(aliases, "SHORT"), null);
  assert.equal(normalizeWidget(aliases, "Long!"), null);
  const punctuated = spec([{ ...field, options: [{ value: "one", label: "Pick!" }, { value: "two", label: "Pick" }] }]);
  assert.deepEqual(normalizeWidget(punctuated, "Pick!"), { length: "one" });
  assert.deepEqual(normalizeWidget(punctuated, "Pick"), { length: "two" });
  assert.deepEqual(normalizeWidget(punctuated, "Pick?"), { length: "two" });
  assert.equal(normalizeWidget(punctuated, "Pick ?"), null);
  const punctuationValue = spec([{ ...field, options: [{ value: "blue", label: "Red!" }, { value: "red", label: "Blue" }] }]);
  assert.equal(normalizeWidget(punctuationValue, "Red!"), null, "the end mark cannot hide a conflicting value");
  const multi = spec([{ ...field, type: "multi_choice", options: [{ value: "one", label: "Two" }, { value: "two", label: "One" }] }]);
  assert.equal(normalizeWidget(multi, "TWO, ONE!"), null);
  assert.equal(normalizeWidget(multi, "Two!, One"), null, "punctuation fallback applies only to the final list item");
  const unicode = spec([{ ...field, options: [{ value: "k", label: "Kay" }, { value: "other", label: "Other" }] }]);
  assert.equal(normalizeWidget(unicode, "K"), null, "value comparison is ASCII case insensitive, not Unicode folding");
});

test("none explicitly empties multi-choice and cannot be captured by its options", () => {
  const multi = spec([{ ...field, type: "multi_choice" }]);
  for (const answer of ["none", " NONE ", "None!", "none.", "none?"]) assert.deepEqual(normalizeWidget(multi, answer), { length: [] });
  for (const answer of ["none!!", "none .", "none, Short", ""]) assert.equal(normalizeWidget(multi, answer), null);
  for (const option of [{ value: "none", label: "No extras" }, ...[" NONE ", "None!", " none. ", "NONE?"].map((label) => ({ value: "empty", label }))]) {
    assert.equal(widgetSpec(spec([{ ...field, type: "multi_choice", options: [option, choices[0]] }])), null);
    assert.ok(widgetSpec(spec([{ ...field, options: [option, choices[0]] }])), "none is reserved only for multi-choice");
  }
});

test("multi-field alias collisions are rejected while ordered answers remain available", () => {
  const form = spec([
    { type: "text_input", id: "first", label: "Second" },
    { type: "text_input", id: "second", label: "Name: given; family" },
    { type: "multi_choice", id: "topics", label: "Name: given; family", options: choices },
  ]);
  assert.ok(widgetSpec(form));
  assert.equal(normalizeWidget(form, "FIRST:Ada;second:Lin;topics:none"), null);
  assert.deepEqual(normalizeWidget(form, "Ada;Lin;none"), { first: "Ada", second: "Lin", topics: [] });
  assert.equal(normalizeWidget(form, "Second:Ada;second:Lin;topics:none"), null, "the field ID conflicts with another field's label");
  assert.equal(normalizeWidget(form, "first:Ada;Name: given; family:Lin;topics:none"), null);
  const mixed = spec([{ type: "text_input", id: "first", label: "Name" }, { ...field, id: "second", label: "Format" }]);
  assert.deepEqual(normalizeWidget(mixed, "first:Ada;Format:Long"), { first: "Ada", second: "long" });
  const fallback = widgetFallback(form);
  assert.ok(fallback.includes("First, Second: Enter or say your answer."));
  assert.ok(fallback.includes("Second, Name: given; family: Enter or say your answer."));
  assert.ok(fallback.includes("or say none."));
  assert.ok(fallback.endsWith("You can answer naturally, or give answers in this field order: Second, Name: given; family, Name: given; family. All fields are required."));
});

test("the full serialized object answer has a 16384-byte cap, including JSON escaping", () => {
  const fields = Array.from({ length: 8 }, (_, index): WidgetComponent => ({ type: "text_input", id: `field${index}`, label: `Field ${index}` }));
  const form = spec(fields);
  assert.ok(widgetSpec(form));
  const answer: Record<string, string> = Object.fromEntries(fields.map((_, index) => [`field${index}`, "x".repeat(2048)]));
  const bytes = (value: unknown) => new TextEncoder().encode(JSON.stringify(value)).length;
  assert.equal(widgetValue(form, answer), false);
  answer.field7 = answer.field7.slice(0, 2048 - (bytes(answer) - 16384));
  assert.equal(bytes(answer), 16384);
  assert.ok(widgetValue(form, answer));
  assert.deepEqual(normalizeWidget(form, Object.entries(answer).map(([id, text]) => `${id}:${text}`).join(";")), answer);
  answer.field7 += "x";
  assert.equal(bytes(answer), 16385);
  assert.equal(widgetValue(form, answer), false);
  assert.equal(normalizeWidget(form, Object.entries(answer).map(([id, text]) => `${id}:${text}`).join(";")), null);
  const escaped = Object.fromEntries(fields.map((_, index) => [`field${index}`, "\"".repeat(1024)]));
  assert.equal(widgetValue(form, escaped), false, "JSON escaping counts toward the total even when every raw field is within its limit");
});


test("option positions follow displayed order and reject conflicting aliases", () => {
  for (const text of ["first", "The first one!", "1", "the 1st option", "FIRST choice?"]) {
    assert.deepEqual(normalizeWidget(spec(), text), { length: "short" }, text);
  }
  for (const text of ["second", "the second one", "last", "the last one.", "2nd choice"]) {
    assert.deepEqual(normalizeWidget(spec(), text), { length: "long" }, text);
  }
  for (const text of ["third", "ninth", "0", "the second one please", "I guess the second one", "first!!", "first .", "the  first", "one"]) {
    assert.equal(normalizeWidget(spec(), text), null, text);
  }
  const aliases = spec([{ ...field, options: [{ value: "last", label: "Second" }, { value: "other", label: "First!" }] }]);
  assert.equal(normalizeWidget(aliases, "last"), null);
  assert.deepEqual(normalizeWidget(aliases, "second."), { length: "last" });
  assert.deepEqual(normalizeWidget(aliases, "first!"), { length: "other" });
  const numbers = spec([{ ...field, options: [{ value: "two", label: "2" }, { value: "three", label: "3" }, { value: "four", label: "4" }] }]);
  assert.deepEqual(normalizeWidget(numbers, "2"), { length: "two" });
  assert.deepEqual(normalizeWidget(numbers, "2!"), { length: "two" });
  assert.deepEqual(normalizeWidget(numbers, "the second one"), { length: "three" });
  const multi = spec([{ ...field, type: "multi_choice" }]);
  assert.deepEqual(normalizeWidget(multi, "last, the first one!"), { length: ["short", "long"] });
  for (const text of ["first, first", "last, second", "first!, last", "first, third"]) assert.equal(normalizeWidget(multi, text), null);
  const commaLabel = spec([{ ...field, type: "multi_choice", options: [{ value: "both", label: "Tea, coffee" }, choices[0]] }]);
  assert.equal(normalizeWidget(commaLabel, "Tea, coffee!"), null, "comma-bearing labels with unmatched pieces require server interpretation");
  assert.deepEqual(normalizeWidget(commaLabel, "both"), { length: ["both"] });
});

test("ordered complete answers follow depth-first field order without requiring field IDs", () => {
  const form = spec([{ type: "text", text: "Details" }, { type: "group", label: "Plan", components: [
    { type: "text_input", id: "name", label: "Name" }, field,
  ] }]);
  for (const text of ["Ada; the last one!", "Ada; second", "Name:Ada;length:long"]) {
    assert.deepEqual(normalizeWidget(form, text), { name: "Ada", length: "long" }, text);
  }
  for (const text of ["Ada", "Ada, second", "Ada;long;extra", "Ada,long,extra", "Ada;;long", "Name:Ada,long", "Name:Ada;last"]) {
    assert.equal(normalizeWidget(form, text), null, text);
  }
  const mixed = spec([field, { ...field, type: "multi_choice", id: "extras", label: "Extras" }, { type: "text_input", id: "note", label: "Note" }]);
  assert.deepEqual(normalizeWidget(mixed, "second; last, first; Tuesday, after lunch"), { length: "long", extras: ["short", "long"], note: "Tuesday, after lunch" });
  assert.deepEqual(normalizeWidget(mixed, "first; none; No extras"), { length: "short", extras: [], note: "No extras" });
  assert.equal(normalizeWidget(mixed, "first, none, No extras"), null, "multi-choice commas cannot also delimit fields");
  assert.equal(normalizeWidget(spec([{ type: "text_input", id: "a", label: "A" }, { type: "text_input", id: "b", label: "B" }]), "a:Ada;a:Lin"), null, "malformed named answers cannot fall back to ordered text");
});

test("canonical fallback enumerates option positions and field order without demanding IDs", () => {
  assert.equal(widgetFallback(spec()), "Choose a format.\n\nFirst, Length: 1. Short (short); 2. Long (long). Choose one label, value, or position.\nYou can answer naturally, or give answers in this field order: Length. All fields are required.");
  assert.equal(widgetFallback(spec([{ type: "group", label: "Details", components: [field, { type: "text_input", id: "name", label: "Name" }] }])), "Choose a format.\n\nDetails:\nFirst, Length: 1. Short (short); 2. Long (long). Choose one label, value, or position.\nSecond, Name: Enter or say your answer.\nYou can answer naturally, or give answers in this field order: Length, Name. All fields are required.");
});

test("every nonempty attachment-free spoken widget answer is bound without client interpretation", () => {
  for (const text of ["I guess the second one", "I'm not sure", "short or long", "Actually, make it the longer version", "\ufeff", "do something unrelated"]) {
    assert.equal(boundAnswerValue([message()], "question", text), null, text);
    assert.equal(shouldBindAnswer([message()], "question", text, 0, true), true, text);
    assert.equal(shouldBindAnswer([message()], "question", text, 0, false), false, "typed nonmatches stay ordinary chat");
    assert.equal(shouldBindAnswer([message()], "question", text, 1, true), false, "attachments stay ordinary chat");
  }
  assert.equal(shouldBindAnswer([message()], "question", " \n\t\u0085 ", 0, true), false);
  assert.equal(shouldBindAnswer([message()], null, "I guess the second one", 0, true), false, "no captured generic target means no inferred binding");
  assert.equal(shouldBindAnswer([message()], "question", "second"), true);
  const stale = message(widget({ revision: 2, state: "stale", reason: "superseded" }));
  assert.equal(shouldBindAnswer([stale], "question", "I guess the second one", 0, true), true, "routing classification preserves captured stale target so the freshness guard can reject it");
  const { spec: _, ...binary } = widget();
  assert.equal(shouldBindAnswer([{ ...message(), widget: { ...binary, type: "confirmation" } }], "question", "I guess yes", 0, true), false, "legacy yes/no remains deterministic");
});

test("a completed clarification selects only the fresh pending widget and never resolves the old one", () => {
  const stale = message(widget({ revision: 2, state: "stale", reason: "superseded" }));
  const clarification = { ...message(widget({ id: "clarification", spec: { ...spec(), spoken: "Which length did you mean?" } })), id: "clarification-message", created_at_ms: 3 };
  const rawUser = { ...message(), id: "raw-transcript", role: "user" as const, widget: undefined, text: "short or long", created_at_ms: 2 };
  const rows = [stale, rawUser, clarification];
  assert.equal(pendingConfirmation(rows), "clarification");
  assert.equal(shouldBindAnswer(rows, "question", rawUser.text, 0, true), true);
  assert.equal(shouldBindAnswer(rows, "clarification", "I guess the first one", 0, true), true);
  assert.equal(confirmation(stale.widget)?.response, null);
  assert.equal(isConfirmationAnswer(rawUser, rows), false, "clarification is not an accepted structured answer");
});


test("comma-ordered answers require every field to be a single choice, never free text", () => {
  const environment: WidgetComponent = { type: "single_choice", id: "environment", label: "Environment", options: [{ value: "staging", label: "Staging" }, { value: "production", label: "Production" }] };
  const mixed = spec([environment, { type: "text_input", id: "notes", label: "Notes" }]);
  for (const text of ["staging, I guess", "staging, production", "second, first"]) {
    assert.equal(normalizeWidget(mixed, text), null, text);
    const rows = [message(widget({ spec: mixed }))];
    assert.equal(shouldBindAnswer(rows, "question", text, 0, true), true, "raw speech still reaches server interpretation");
    assert.equal(shouldBindAnswer(rows, "question", text), false, "nonmatching typed text remains chat");
  }
  assert.deepEqual(normalizeWidget(mixed, "staging; I guess"), { environment: "staging", notes: "I guess" });
  const choiceOnly = spec([environment, { ...field, type: "buttons" }]);
  assert.deepEqual(normalizeWidget(choiceOnly, "staging, last!"), { environment: "staging", length: "long" });
  assert.deepEqual(normalizeWidget(choiceOnly, "second; first"), { environment: "production", length: "short" });
});

test("stored version-1 specs survive current fallback growth without losing pending or resolved widgets", () => {
  const oldSpec: WidgetSpec = { spoken: "p".repeat(1800), components: Array.from({ length: 12 }, (_, index) => ({ type: "text_input", id: `f${index}`, label: "L".repeat(100) })) };
  const outcomeBytes = (text: string) => new TextEncoder().encode(JSON.stringify({ type: "widget", version: 1, fallback_text: text })).length;
  const legacy = legacyWidgetFallback(oldSpec);
  assert.ok(new TextEncoder().encode(JSON.stringify(oldSpec)).length <= 4096);
  assert.ok(outcomeBytes(legacy) <= 4096);
  assert.ok(outcomeBytes(widgetFallback(oldSpec)) > 4096, "regression fixture must exceed only the new fallback budget");
  assert.deepEqual(widgetSpec(oldSpec), oldSpec);
  const oldPending = widget({ spec: oldSpec, prompt: legacy });
  assert.deepEqual(confirmation(oldPending), oldPending);
  assert.equal(pendingConfirmation([message(oldPending)]), "question");
  const values = Object.fromEntries(Array.from({ length: 12 }, (_, index) => [`f${index}`, `Answer ${index}`]));
  const resolved = widget({ spec: oldSpec, prompt: legacy, revision: 2, state: "resolved", response: { ...receipt, value: values } });
  assert.deepEqual(confirmation(resolved), resolved);
  assert.deepEqual(mergeMessage(message(resolved), message(oldPending)).widget, resolved);
  assert.equal(pendingConfirmation([message(resolved)]), null);
  const oversizedBoth: WidgetSpec = { ...oldSpec, spoken: "p".repeat(2048), components: oldSpec.components.map((component) => ({ ...component, label: "L".repeat(123) })) };
  assert.ok(outcomeBytes(legacyWidgetFallback(oversizedBoth)) > 4096);
  assert.ok(outcomeBytes(widgetFallback(oversizedBoth)) > 4096);
  assert.equal(widgetSpec(oversizedBoth), null);
  assert.equal(widgetSpec({ ...oldSpec, action: "execute" }), null, "compatibility does not bypass structural validation");
});

test("legacy fallback exactly preserves original single and grouped version-1 wording", () => {
  assert.equal(legacyWidgetFallback(spec()), "Choose a format.\n\nLength (length): Short (short); Long (long). Choose one label or value.\nReply with your answer. All fields are required.");
  const grouped = spec([{ type: "text", text: "Context" }, { type: "group", label: "Questions", components: [{ ...field, type: "multi_choice" }, { type: "text_input", id: "notes", label: "Notes" }] }]);
  assert.equal(legacyWidgetFallback(grouped), "Choose a format.\n\nContext\nQuestions:\nLength (length): Short (short); Long (long). Select any; separate spoken choices with commas, or say none.\nNotes (notes): Enter or say your answer.\nAnswer every field as field_id: answer; field_id: answer. Use the field IDs shown in parentheses. All fields are required.");
});


test("ambiguous multi-choice lists are not guessed while historical receipts survive", () => {
  const colors = spec([{ type: "multi_choice", id: "colors", label: "Colors", options: [
    { value: "red", label: "Red" }, { value: "blue", label: "Blue" }, { value: "both", label: "Red, Blue" },
  ] }]);
  for (const text of ["red, blue", "Red, Blue!"]) {
    assert.equal(normalizeWidget(colors, text), null, text);
  }
  for (const text of ["BLUE, RED.", "first, second"]) {
    assert.deepEqual(normalizeWidget(colors, text), { colors: ["red", "blue"] }, text);
  }
  assert.deepEqual(normalizeWidget(colors, "both"), { colors: ["both"] });
  assert.deepEqual(normalizeWidget(colors, "the last one"), { colors: ["both"] });
  assert.deepEqual(normalizeWidget(colors, "Red"), { colors: ["red"] });
  const storedReceipt = widget({ spec: colors, prompt: legacyWidgetFallback(colors), state: "resolved", revision: 2,
    response: { ...receipt, value: { colors: ["red", "blue"] } },
  });
  assert.deepEqual(confirmation(storedReceipt), storedReceipt);
  assert.deepEqual(mergeMessage(message(storedReceipt), message(widget({ spec: colors }))).widget, storedReceipt);
});


test("text defaults are optional, bounded inert strings only on text inputs", () => {
  const text = { type: "text_input", id: "name", label: "Name" } as const;
  assert.deepEqual(widgetDefaults(spec([text, field])), {});
  for (const value of ["Ada", "  Ada  ", "First line\nSecond\tline", "<img src=x onerror=alert(1)>", "é".repeat(1024), "😀".repeat(512)]) {
    const form = spec([{ type: "group", label: "Details", components: [{ ...text, default_value: value }] }]);
    assert.deepEqual(widgetSpec(form), form);
    assert.deepEqual(widgetDefaults(form), { name: value });
  }
  for (const value of [null, undefined, 1, false, [], {}, "", " \n\t", "x\0", "x\r", "\u0085", "\ud800", "é".repeat(1025), "x".repeat(2049)]) {
    assert.equal(widgetSpec(spec([{ ...text, default_value: value } as never])), null);
  }
  for (const component of [field, { type: "text", text: "Context" }, { type: "group", label: "Group", components: [text] }]) {
    assert.equal(widgetSpec(spec([{ ...component, default_value: "Not a text field" } as never])), null);
  }
  assert.equal(widgetSpec(spec([{ ...text, default_value: "x".repeat(2048) }, { ...text, id: "other", default_value: "x".repeat(2048) }])), null, "defaults count toward the complete spec byte limit");
});

test("text defaults never supply missing answers or change fallback and receipt semantics", () => {
  const text = { type: "text_input", id: "name", label: "Name", default_value: "Ada" } as const;
  const form = spec([field, text]);
  assert.deepEqual(widgetDefaults(form), { name: "Ada" });
  assert.equal(widgetValue(form, { length: "short" }), false);
  assert.equal(normalizeWidget(form, "length: short"), null);
  assert.equal(widgetValue(form, { length: "short", name: "" }), false);
  assert.ok(widgetValue(form, { length: "short", name: "Ada" }));
  assert.ok(widgetValue(form, { length: "short", name: "Grace" }));
  assert.deepEqual(normalizeWidget(form, "length: short; name: Grace"), { length: "short", name: "Grace" });
  assert.equal(widgetFallback(form), widgetFallback(spec([field, { type: "text_input", id: "name", label: "Name" }])));
  const original = message(widget({ spec: form }));
  assert.equal(mergeMessage(original, structuredClone(original)).widgetConflict, undefined);
  const changed = message(widget({ spec: spec([field, { ...text, default_value: "Grace" }]) }));
  assert.equal(mergeMessage(original, changed).widgetConflict, true, "a changed default is a changed spec, not a form reset");
});
