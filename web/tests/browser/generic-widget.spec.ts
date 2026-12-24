import type { Locator, Page } from "@playwright/test";
import {
  askLive, chat, composer, connection, deferred, emit, expect, message, openChat, test, widget,
  type ConfirmationFixture, type Widget, type WireMessage,
} from "./confirmation-fixtures";
import { mockVoice, startVoice, voiceStatus } from "./voice-fixtures";
import { legacyWidgetFallback, widgetFallback, type WidgetSpec } from "../../src/widget";

const ID = "widget-17";
const SPOKEN = "Help me plan the next step.";
const FALLBACK = "Help me plan the next step.\n\nChoose a pace, a format, topics, and a time in your reply.";
const components = [
  { type: "text", text: "All four answers are required." },
  { type: "buttons", id: "pace", label: "Pace", options: [
    { value: "quick", label: "Quick" }, { value: "careful", label: "Careful" },
  ] },
  { type: "single_choice", id: "format", label: "Format", options: [
    { value: "outline", label: "Outline" }, { value: "example", label: "Example" },
  ] },
  { type: "multi_choice", id: "topics", label: "Topics", options: [
    { value: "setup", label: "Setup" }, { value: "testing", label: "Testing" },
  ] },
  { type: "text_input", id: "time", label: "Preferred time" },
];
const generic = (extra: Partial<Widget> = {}): Widget => widget({
  type: "widget", id: ID, prompt: FALLBACK, spec: {
    spoken: SPOKEN, components: [components[0], { type: "group", label: "Plan details", components: components.slice(1) }],
  }, ...extra,
});
const genericMessage = (extra: Partial<Widget> = {}) => message({ text: FALLBACK, widget: generic(extra) });
const panel = (page: Page) => page.locator("section.confirmation");
const answers = { pace: "careful", format: "example", topics: ["setup", "testing"], time: "Tuesday morning" };
const resolved = (requestId = "answer-17") => genericMessage({
  state: "resolved", revision: 3, response: {
    request_id: requestId, value: answers, source: "button",
    user_message_id: requestId, reply_message_id: `reply:${requestId}`,
  },
});
const singleButtons = () => generic({ spec: { spoken: "Choose a pace.", components: [components[1]] } });

async function fillAnswers(page: Page) {
  await panel(page).getByRole("button", { name: "Careful", exact: true }).click();
  await panel(page).getByRole("radio", { name: "Example", exact: true }).check();
  await panel(page).getByRole("checkbox", { name: "Setup", exact: true }).check();
  await panel(page).getByRole("checkbox", { name: "Testing", exact: true }).check();
  await panel(page).getByRole("textbox", { name: /^Preferred time(?: \(required\))?$/ }).fill(answers.time);
}

const summary = (form: Locator, label = "Submitted answers") => form.getByRole("region", { name: label, exact: true });

async function expectSavedAnswers(form: Locator, label = "Submitted answers", topics = ["Setup", "Testing"], time = answers.time) {
  const saved = summary(form, label);
  await expect(form.getByText(label, { exact: true })).toBeVisible();
  await expect(saved).toBeVisible();
  await expect(form.getByText(/^For a text reply, use /)).toHaveCount(0);
  await expect(saved.locator("dt")).toHaveText(["Pace", "Format", "Topics", "Preferred time"]);
  await expect(saved.locator("dd")).toHaveCount(4);
  await expect(saved.locator("dd").nth(0)).toHaveText("Careful");
  await expect(saved.locator("dd").nth(1)).toHaveText("Example");
  for (const topic of topics) await expect(saved.locator("dd").nth(2)).toContainText(topic);
  await expect(saved.locator("dd").nth(3)).toHaveText(time);
  await expect(form.getByRole("button", { name: "Careful", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(form.getByRole("button", { name: "Quick", exact: true })).toHaveAttribute("aria-pressed", "false");
  await expect(form.getByRole("radio", { name: "Example", exact: true })).toBeChecked();
  await expect(form.getByRole("radio", { name: "Outline", exact: true })).not.toBeChecked();
  for (const topic of ["Setup", "Testing"]) {
    const checkbox = form.getByRole("checkbox", { name: topic, exact: true });
    if (topics.includes(topic)) await expect(checkbox).toBeChecked();
    else await expect(checkbox).not.toBeChecked();
  }
  await expect(form.getByRole("textbox", { name: /^Preferred time/ })).toHaveValue(time.replace(/\n/g, ""));
  for (const control of await form.locator(".widget-form button, .widget-form input").all()) await expect(control).toBeDisabled();
}

test.beforeEach(async ({ fixture }) => { fixture.messages = [genericMessage()]; });

test("mixed required fields submit one object without consuming the draft or attachment", async ({ page, fixture }, testInfo) => {
  await openChat(page);
  const form = panel(page);
  const submit = form.getByRole("button", { name: "Submit answers", exact: true });
  await expect(form.getByText(SPOKEN, { exact: true })).toBeVisible();
  await expect(form.getByText("All four answers are required.", { exact: true })).toBeVisible();
  await expect(form.getByRole("group", { name: "Plan details", exact: true })).toBeVisible();
  if (await submit.isEnabled()) await submit.click();
  expect(fixture.posts).toEqual([]);
  await expect(form.getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  await form.getByRole("button", { name: "Careful", exact: true }).click();
  if (await submit.isEnabled()) await submit.click();
  expect(fixture.posts).toEqual([]);
  await expect(form.getByRole("button", { name: "Careful", exact: true })).toHaveAttribute("aria-pressed", "true");
  await form.getByRole("radio", { name: "Example", exact: true }).check();
  await form.getByRole("textbox", { name: /^Preferred time(?: \(required\))?$/ }).fill(answers.time);
  // A required field must be present; an untouched multi-choice is not an answer.
  if (await submit.isEnabled()) await submit.click();
  expect(fixture.posts).toEqual([]);
  await form.getByRole("checkbox", { name: "Setup", exact: true }).check();
  await form.getByRole("checkbox", { name: "Testing", exact: true }).check();
  await form.getByRole("textbox", { name: /^Preferred time(?: \(required\))?$/ }).fill("   ");
  if (await submit.isEnabled()) await submit.click();
  expect(fixture.posts).toEqual([]);
  await form.getByRole("textbox", { name: /^Preferred time(?: \(required\))?$/ }).fill(answers.time);
  await expect(submit).toBeEnabled();
  await composer(page).fill("Keep my unrelated draft.");
  await page.locator('.composer input[type="file"]').setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("notes") });
  await expect(page.getByRole("button", { name: "Remove notes.txt" })).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("widget-ready.png"), fullPage: true });
  if (testInfo.project.use.hasTouch) await submit.tap();
  else await submit.click();
  await expect(form.getByRole("status")).toHaveText("Answer submitted.");
  await expectSavedAnswers(form);
  await expect(page.locator(".row.user")).toHaveCount(0);
  await expect(page.locator(".user-actions").getByRole("button", { name: "Copy", exact: true })).toHaveCount(0);
  expect(fixture.posts).toEqual([{
    path: `/api/chats/${chat.id}/widgets/${ID}/responses`,
    body: { request_id: expect.any(String), value: answers },
  }]);
  expect(String(fixture.posts[0].body.request_id)).not.toBe("");
  expect(fixture.uploads).toEqual([]);
  await expect(composer(page)).toHaveValue("Keep my unrelated draft.");
  await expect(page.getByRole("button", { name: "Remove notes.txt" })).toBeVisible();
  for (const control of await form.locator(".widget-form button, .widget-form input").all()) await expect(control).toBeDisabled();
  await page.screenshot({ path: testInfo.outputPath("widget-resolved.png"), fullPage: true });

  // The ordinary next action still works, including its preserved attachment.
  await page.getByRole("button", { name: "Send message", exact: true }).click();
  await expect(composer(page)).toHaveValue("");
  await expect.poll(() => fixture.posts.length).toBe(2);
  expect(fixture.uploads).toHaveLength(1);
  expect(fixture.posts[1]).toMatchObject({
    path: `/api/chats/${chat.id}/messages`,
    body: { text: "Keep my unrelated draft.", attachments: ["notes.txt"] },
  });
  expect(fixture.posts[1].body).not.toHaveProperty("confirmation_id");
  await expect(form.getByRole("status")).toHaveText("Answer submitted.");
});

test("None explicitly answers a required untouched multi-choice with an empty array", async ({ page, fixture }) => {
  await openChat(page);
  const form = panel(page);
  const none = form.getByRole("button", { name: "None", exact: true });
  const submit = form.getByRole("button", { name: "Submit answers", exact: true });
  await expect(none).toHaveAttribute("type", "button");
  await expect(none).toHaveAttribute("aria-pressed", "false");
  await form.getByRole("button", { name: "Careful", exact: true }).click();
  await form.getByRole("radio", { name: "Example", exact: true }).check();
  await form.getByRole("textbox", { name: /^Preferred time(?: \(required\))?$/ }).fill(answers.time);
  await submit.click();
  await expect(form.getByRole("alert")).toHaveText("Complete every field with a valid answer before submitting.");
  expect(fixture.posts).toEqual([]);
  await none.click();
  await expect(none).toHaveAttribute("aria-pressed", "true");
  expect(fixture.posts).toEqual([]); // None selects an answer; it does not submit the form.
  await form.getByRole("checkbox", { name: "Setup", exact: true }).check();
  await expect(none).toHaveAttribute("aria-pressed", "false");
  await none.click();
  await expect(none).toHaveAttribute("aria-pressed", "true");
  for (const checkbox of await form.getByRole("checkbox").all()) await expect(checkbox).not.toBeChecked();
  await submit.click();
  await expect(form.getByRole("status")).toHaveText("Answer submitted.");
  await expect(none).toBeDisabled();
  expect(fixture.posts).toHaveLength(1);
  expect(fixture.posts[0].body.value).toEqual({ ...answers, topics: [] });
  await expectSavedAnswers(form, "Submitted answers", ["None"]);
  await page.reload();
  await expectSavedAnswers(form, "Submitted answers", ["None"]);
  await expect(none).toHaveAttribute("aria-pressed", "true");
  for (const checkbox of await form.getByRole("checkbox").all()) await expect(checkbox).not.toBeChecked();
  await expect(page.locator(".row.user")).toHaveCount(0);
  expect(fixture.posts).toHaveLength(1);
});

test("one buttons field submits directly and rapid duplicate activation dispatches once", async ({ page, fixture }) => {
  fixture.messages = [message({ text: FALLBACK, widget: singleButtons() })];
  const release = deferred();
  fixture.response = async (route, posted) => { await release.promise; await fixture.admit(route, posted); };
  await openChat(page);
  const form = panel(page);
  const quick = form.getByRole("button", { name: "Quick", exact: true });
  const careful = form.getByRole("button", { name: "Careful", exact: true });
  await expect(quick).toBeEnabled();
  await expect(form.getByRole("button", { name: "Submit answers", exact: true })).toHaveCount(0);
  await expect(quick).toHaveAttribute("type", "button");
  const box = await quick.boundingBox();
  expect(box!.height).toBeGreaterThanOrEqual(44);
  expect(box!.width).toBeGreaterThanOrEqual(44);
  await quick.focus();
  await page.keyboard.press("Tab");
  await expect(careful).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(quick).toBeFocused();
  await quick.evaluate((button: HTMLButtonElement) => { button.click(); button.click(); button.click(); });
  await expect.poll(() => fixture.posts.length).toBe(1);
  await expect(quick).toBeDisabled();
  await expect(careful).toBeDisabled();
  await expect(form.getByRole("status")).toHaveText("Sending answer…");
  expect(fixture.posts[0].body).toEqual({ request_id: expect.any(String), value: { pace: "quick" } });
  release.resolve();
  await expect(form.getByRole("status")).toHaveText("Answer submitted.");
  expect(fixture.posts).toHaveLength(1);
});

test("old snapshots and duplicate SSE cannot revive a resolved form, and reload never submits", async ({ page, fixture }) => {
  await openChat(page);
  await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  fixture.messages.push(message({ id: "snapshot-marker", role: "notice", text: "Older snapshot arrived.", widget: undefined }));
  const gate = { arrived: deferred(), release: deferred() };
  fixture.nextSnapshot = gate;
  await emit(page, { type: "lagged" });
  await gate.arrived.promise;
  const answer = resolved();
  fixture.messages = [answer];
  await emit(page, { type: "message", message: answer });
  await emit(page, { type: "message", message: answer });
  await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
  gate.release.resolve();
  await expect(page.getByText("Older snapshot arrived.", { exact: true })).toBeVisible();
  await emit(page, { type: "message", message: genericMessage() });
  await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
  for (const control of await panel(page).locator(".widget-form button, .widget-form input").all()) await expect(control).toBeDisabled();
  await page.reload();
  await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
  for (const control of await panel(page).locator(".widget-form button, .widget-form input").all()) await expect(control).toBeDisabled();
  expect(fixture.posts).toEqual([]);
});

test("unknown or malformed specs leave the full readable fallback and no widget controls", async ({ page, fixture }) => {
  const malformed = [
    { spoken: SPOKEN, components: [{ ...components[1], url: "https://example.com/execute" }] },
    { spoken: SPOKEN, components: [{ type: "html", text: "<button>Execute</button>" }] },
    { spoken: SPOKEN, components: [{ ...components[3], options: [{ value: "same", label: "One" }, { value: "same", label: "Two" }] }] },
    { spoken: SPOKEN, components: [components[1], components[1]] },
    { spoken: SPOKEN, components: [] },
    { spoken: SPOKEN, components: [{ ...components[4], default_value: null }] },
    { spoken: SPOKEN, components: [{ ...components[4], default_value: " " }] },
    { spoken: SPOKEN, components: [{ ...components[1], default_value: "quick" }] },
  ];
  fixture.messages = malformed.map((spec, index) => message({
    id: `malformed-widget-${index}`, text: `Full fallback ${index}: choose a pace in your reply.`, widget: generic({ id: `widget-${index}`, spec }),
  }));
  await openChat(page);
  for (let index = 0; index < malformed.length; index++) {
    await expect(page.getByText(`Full fallback ${index}: choose a pace in your reply.`, { exact: true })).toBeVisible();
  }
  await expect(panel(page)).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^(Quick|Careful|Execute|Submit answers)$/ })).toHaveCount(0);
  expect(fixture.posts).toEqual([]);
});

test("spoken text, component text, labels, and options are inert text rather than markup", async ({ page, fixture }) => {
  const literal = "**literal** <img src=x onerror=alert(1)> https://example.com/approve";
  fixture.messages = [genericMessage({ spec: { spoken: literal, components: [
    { type: "text", text: `Read ${literal}` },
    { type: "text_input", id: "note", label: `Note ${literal}` },
    { type: "buttons", id: "decision", label: `Decision ${literal}`, options: [
      { value: "ok", label: `Option ${literal}` }, { value: "skip", label: "Skip" },
    ] },
  ] } })];
  await openChat(page);
  const form = panel(page);
  await expect(form.getByText(literal, { exact: true })).toBeVisible();
  await expect(form.getByText(`Read ${literal}`, { exact: true })).toBeVisible();
  await expect(form.getByRole("textbox", { name: `Note ${literal}`, exact: false })).toBeEnabled();
  await expect(form.getByRole("button", { name: `Option ${literal}`, exact: true })).toBeEnabled();
  await expect(form.locator("img, a, strong, iframe, script")).toHaveCount(0);
  expect(fixture.posts).toEqual([]);
});

test("a lost response waits for authoritative GET and only explicit retry reuses the same object and request ID", async ({ page, fixture }) => {
  await openChat(page);
  await fillAnswers(page);
  const form = panel(page);
  const gate = { arrived: deferred(), release: deferred() };
  fixture.nextSnapshot = gate;
  fixture.response = async (route, posted) => {
    if (fixture.posts.length === 1) await route.abort("failed");
    else await fixture.admit(route, posted);
  };
  await form.getByRole("button", { name: "Submit answers", exact: true }).click();
  await gate.arrived.promise;
  for (const control of await form.locator(".widget-form button, .widget-form input").all()) await expect(control).toBeDisabled();
  await expect(form.getByRole("button", { name: "Retry same answer", exact: true })).toHaveCount(0);
  expect(fixture.posts).toHaveLength(1);
  gate.release.resolve();
  const retry = form.getByRole("button", { name: "Retry same answer", exact: true });
  await expect(retry).toBeEnabled();
  await expect(form.getByRole("textbox", { name: /^Preferred time(?: \(required\))?$/ })).toHaveValue(answers.time);
  expect(fixture.posts).toHaveLength(1);
  await retry.click();
  await expect(form.getByRole("status")).toHaveText("Answer submitted.");
  expect(fixture.posts).toHaveLength(2);
  expect(fixture.posts[1]).toEqual(fixture.posts[0]);
});

test("disconnect disables every form field until reconnect's authoritative GET finishes", async ({ page, fixture }) => {
  await openChat(page);
  await expect(panel(page).getByRole("textbox", { name: /^Preferred time(?: \(required\))?$/ })).toBeEnabled();
  await connection(page, "disconnect");
  for (const control of await panel(page).locator(".widget-form button, .widget-form input").all()) await expect(control).toBeDisabled();
  const gate = { arrived: deferred(), release: deferred() };
  fixture.nextSnapshot = gate;
  await connection(page, "open");
  await gate.arrived.promise;
  await expect(panel(page).getByRole("textbox", { name: /^Preferred time(?: \(required\))?$/ })).toBeDisabled();
  gate.release.resolve();
  await expect(panel(page).getByRole("textbox", { name: /^Preferred time(?: \(required\))?$/ })).toBeEnabled();
  await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  expect(fixture.posts).toEqual([]);
});

for (const from of ["new", "open"] as const) {
  test(`a form arriving in ${from === "new" ? "a new" : "an open"} chat can be answered without a reload`, async ({ page, fixture }) => {
    await askLive(page, fixture, from, message({ text: FALLBACK, widget: singleButtons() }));
    await panel(page).getByRole("button", { name: "Careful", exact: true }).click();
    await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
    expect(fixture.posts[1]).toMatchObject({ path: `/api/chats/${chat.id}/widgets/${ID}/responses`, body: { value: { pace: "careful" } } });
    // A newly arrived answer must freeze from its receipt, not regress to an unanswered/hidden pair.
    await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toHaveAttribute("aria-pressed", "true");
    await expect(summary(panel(page)).locator("dd")).toHaveText(["Careful"]);
    await expect(page.locator(".row.user .bubble")).toHaveText("Ask me something.");
    await page.reload();
    await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
    await expect(summary(panel(page)).locator("dd")).toHaveText(["Careful"]);
    await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".row.user .bubble")).toHaveText("Ask me something.");
    expect(fixture.posts).toHaveLength(2);
  });
}

for (const state of ["stale", "unresolved"] as const) {
  test(`${state} generic forms remain noninteractive after reload`, async ({ page, fixture }) => {
    fixture.messages = [genericMessage({
      state, revision: 4, reason: state === "stale" ? "superseded" : "admission_unknown",
      response: state === "stale" ? null : {
        request_id: "uncertain-17", value: answers, source: "button", user_message_id: null, reply_message_id: null,
      },
    })];
    await openChat(page);
    const status = state === "stale" ? "This question is no longer active." : "Your answer may have been sent. Check the conversation before trying again.";
    await expect(panel(page).getByRole("status")).toHaveText(status);
    await page.reload();
    await expect(panel(page).getByRole("status")).toHaveText(status);
    if (state === "unresolved") await expectSavedAnswers(panel(page), "Answer awaiting confirmation");
    else await expect(panel(page).locator("dl")).toHaveCount(0);
    for (const control of await panel(page).locator(".widget-form button, .widget-form input").all()) await expect(control).toBeDisabled();
    expect(fixture.posts).toEqual([]);
  });
}

for (const blocked of ["archived", "busy"] as const) {
  test(`${blocked} chats cannot dispatch a generic form`, async ({ page, fixture }) => {
    if (blocked === "archived") fixture.chat.archived_at_ms = chat.updated_at_ms + 1;
    else fixture.messages.push(message({ id: "running-reply", text: "", status: "pending", widget: undefined }));
    await openChat(page);
    await expect(panel(page)).toBeVisible();
    for (const control of await panel(page).locator(".widget-form button, .widget-form input").all()) await expect(control).toBeDisabled();
    expect(fixture.posts).toEqual([]);
  });
}


test("a typed answer that is one option's ID and another's label is not guessed", async ({ page, fixture }) => {
  fixture.messages = [message({ text: FALLBACK, widget: generic({ spec: { spoken: "Choose a pace.", components: [{ ...components[1], options: [
    { value: "quick", label: "Careful" }, { value: "careful", label: "Quick" },
  ] }] } }) })];
  fixture.response = async (route, posted) => {
    const requestId = String(posted.body.request_id);
    await route.fulfill({ json: { messages: [
      message({ id: requestId, role: "user", text: "QUICK!", widget: undefined }),
      message({ id: `reply:${requestId}`, text: "Which one?", widget: undefined }),
    ] } });
  };
  await openChat(page);
  await expect(panel(page)).toBeVisible();
  await composer(page).fill("QUICK!");
  await composer(page).press("Enter");
  await expect(page.getByText("Which one?")).toBeVisible();
  // It goes as an ordinary message, bound to no answer.
  expect(fixture.posts).toHaveLength(1);
  expect(fixture.posts[0].body).not.toHaveProperty("confirmation_id");
});

for (const scenario of [
  ...["the second one", "2", "2nd!"].map((text) => ({
    name: `typed ordinal ${JSON.stringify(text)} binds by displayed position and permits the next ordinary message`,
    spec: { spoken: "Choose a pace.", components: [components[1]] },
    text, value: { pace: "careful" },
  })),
  {
    name: "ordered mixed-field ordinal answers bind and permit the next ordinary message",
    spec: generic().spec!,
    text: "2;the last choice;2nd,1st;Tuesday morning", value: answers,
  },
  {
    name: "field IDs bind complete answers with separator-bearing labels and none selections",
    spec: { spoken: SPOKEN, components: components.slice(1).map((component) => ({ ...component, label: "Answer: one; two" })) },
    text: "pace:Careful;format:Example;topics:None!;time:Tuesday morning", value: { ...answers, topics: [] },
  },
]) {
  test(scenario.name, async ({ page, fixture }) => {
    const question = generic({ spec: scenario.spec });
    fixture.messages = [message({ text: FALLBACK, widget: question })];
    // Return the server's deterministic canonical receipt; the browser must bind the grammar before sending.
    fixture.response = async (route, posted) => {
      const requestId = String(posted.body.request_id);
      fixture.messages = [message({ text: FALLBACK, widget: { ...question, state: "resolved", revision: 3, response: {
        request_id: requestId, value: scenario.value, source: "text", user_message_id: requestId, reply_message_id: `reply:${requestId}`,
      } } }), message({ id: requestId, role: "user", text: scenario.text, widget: undefined,
        confirmation_response: { widget_id: ID, value: scenario.value, source: "text" } }), message({ id: `reply:${requestId}`, text: "Got it.", widget: undefined })];
      await route.fulfill({ json: { messages: fixture.messages } });
    };
    await openChat(page);
    await expect(panel(page)).toBeVisible();
    await composer(page).fill(scenario.text);
    await composer(page).press("Enter");
    await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
    expect(fixture.posts).toHaveLength(1);
    expect(fixture.posts[0]).toMatchObject({ path: `/api/chats/${chat.id}/messages`, body: {
      text: scenario.text, spoken: false, attachments: [], confirmation_id: ID,
    } });
    expect(fixture.posts[0].body).not.toHaveProperty("value");
    await expect(composer(page)).toHaveValue("");
    await expect(panel(page).getByText("Submitted answers", { exact: true })).toBeVisible();
    await expect(summary(panel(page)).locator("dd")).toHaveCount(Object.keys(scenario.value).length);
    await expect(page.locator(".row.user")).toHaveCount(0);
    await page.reload();
    await expect(summary(panel(page))).toBeVisible();
    await expect(page.locator(".row.user")).toHaveCount(0);
    expect(fixture.posts).toHaveLength(1);

    fixture.response = null;
    const next = "Explain the next step.";
    await composer(page).fill(next);
    await composer(page).press("Enter");
    await expect.poll(() => fixture.posts.length).toBe(2);
    await expect(composer(page)).toHaveValue("");
    expect(fixture.posts[1]).toEqual({ path: `/api/chats/${chat.id}/messages`, body: {
      request_id: expect.any(String), text: next, spoken: false, attachments: [],
    } });
    expect(fixture.posts[1].body.request_id).not.toBe(fixture.posts[0].body.request_id);
    await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
  });
}


const NATURAL = "I'd like the careful pace with an example, both topics, and Tuesday morning, please.";

/** The server, not the browser, interprets natural speech and returns a canonical receipt. */
const acceptSpoken = (fixture: ConfirmationFixture, question: Widget, value: Record<string, string | string[]> = answers): NonNullable<ConfirmationFixture["response"]> => async (route, posted) => {
  const requestId = String(posted.body.request_id);
  const now = chat.created_at_ms + fixture.posts.length * 2;
  fixture.messages = [...fixture.messages.map((row) => {
    const current = row.widget as Widget | undefined;
    return current?.id === question.id ? { ...row, widget: { ...question, state: "resolved", revision: question.revision + 2, response: {
      request_id: requestId, value, source: "voice", user_message_id: requestId, reply_message_id: `reply:${requestId}`,
    } } } : row;
  }), message({ id: requestId, role: "user", text: String(posted.body.text), created_at_ms: now - 1, widget: undefined,
    confirmation_response: { widget_id: question.id, value, source: "voice" } }),
  message({ id: `reply:${requestId}`, text: "Got it.", created_at_ms: now, widget: undefined })];
  await route.fulfill({ json: { messages: fixture.messages } });
};

function expectSpokenPost(fixture: ConfirmationFixture, index: number, text: string, id: string) {
  expect(fixture.posts[index]).toEqual({ path: `/api/chats/${chat.id}/messages`, body: {
    request_id: expect.any(String), text, spoken: true, attachments: [], confirmation_id: id,
  } });
  expect(String(fixture.posts[index].body.request_id)).not.toBe("");
  // No browser-generated object or synthetic grammar replaces the raw utterance.
  expect(fixture.posts[index].body).not.toHaveProperty("value");
}

test("natural spoken mixed-field answers bind raw text, then the next ordinary utterance stays unbound", async ({ page, fixture }) => {
  fixture.voice = true;
  const voice = await mockVoice(page);
  fixture.response = acceptSpoken(fixture, generic());
  await openChat(page);
  await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  await startVoice(page);
  await voice.say(NATURAL);
  await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
  await expect(voiceStatus(page)).toHaveText("Listening");
  expect(fixture.posts).toHaveLength(1);
  expectSpokenPost(fixture, 0, NATURAL, ID);
  expect(voice.transcriptions).toBe(1);
  await expectSavedAnswers(panel(page), "Understood from voice");
  await expect(page.locator(".row.user")).toHaveCount(0);

  fixture.response = null;
  const next = "Now explain how to get started.";
  await voice.say(next);
  await expect.poll(() => fixture.posts.length).toBe(2);
  await expect(voiceStatus(page)).toHaveText("Listening");
  expect(fixture.posts[1]).toEqual({ path: `/api/chats/${chat.id}/messages`, body: {
    request_id: expect.any(String), text: next, spoken: true, attachments: [],
  } });
  await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
  await expect(page.locator(".row.user .bubble")).toHaveText(next);
  await page.getByRole("button", { name: "End voice mode", exact: true }).click();
  await page.reload();
  await expectSavedAnswers(panel(page), "Understood from voice");
  await expect(page.locator(".row.user .bubble")).toHaveText(next);
  expect(fixture.posts).toHaveLength(2);
});

test("the same natural language typed into the composer is still an ordinary unbound message", async ({ page, fixture }) => {
  await openChat(page);
  await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  await composer(page).fill(NATURAL);
  await composer(page).press("Enter");
  await expect.poll(() => fixture.posts.length).toBe(1);
  await expect(composer(page)).toHaveValue("");
  expect(fixture.posts[0]).toEqual({ path: `/api/chats/${chat.id}/messages`, body: {
    request_id: expect.any(String), text: NATURAL, spoken: false, attachments: [],
  } });
  await expect(panel(page).getByRole("status")).toHaveText("This question is no longer active.");
});

for (const timing of ["before speech ends", "during transcription"] as const) {
  test(`a question replaced ${timing} rejects raw speech instead of retargeting it`, async ({ page, fixture }) => {
    fixture.voice = true;
    const voice = await mockVoice(page);
    await openChat(page);
    await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
    await startVoice(page);
    await voice.start();
    const held = timing === "during transcription" ? voice.holdTranscript() : null;
    if (held) { await voice.end(NATURAL); await held.arrived.promise; }
    const old = genericMessage({ state: "stale", revision: 2, reason: "superseded" });
    const fresh = generic({ id: "widget-replacement", spec: { spoken: "Please choose your plan again.", components } });
    const replacement = message({ id: "reply-replacement", text: fresh.prompt, created_at_ms: chat.created_at_ms + 1, widget: fresh });
    fixture.messages = [old, replacement];
    await emit(page, { type: "message", message: old });
    await emit(page, { type: "message", message: replacement });
    await expect(panel(page).first().getByRole("status")).toHaveText("This question is no longer active.");
    await expect(page.getByText(fresh.spec!.spoken, { exact: true })).toBeVisible();
    if (held) held.release.resolve();
    else await voice.end(NATURAL);
    await expect(page.getByText("The question changed. Review it before sending this answer.", { exact: true })).toBeVisible();
    await expect(voiceStatus(page)).toHaveText("Listening");
    expect(fixture.posts).toEqual([]);

    fixture.response = acceptSpoken(fixture, fresh);
    await voice.say(NATURAL);
    await expect(panel(page).last().getByRole("status")).toHaveText("Answer submitted.");
    expect(fixture.posts).toHaveLength(1);
    expectSpokenPost(fixture, 0, NATURAL, fresh.id);
  });
}

test("switching chats discards a late raw transcript; returning captures a new utterance", async ({ page, fixture }, testInfo) => {
  fixture.voice = true;
  const voice = await mockVoice(page);
  await openChat(page);
  await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  await startVoice(page);
  const held = voice.holdTranscript();
  await voice.say(NATURAL);
  await held.arrived.promise;
  const navigation = testInfo.project.use.isMobile ? page.locator(".topbar") : page.locator("#chat-sidebar");
  await navigation.getByRole("button", { name: "New chat", exact: true }).click();
  await expect(page).toHaveURL(/\/$/);
  await expect(page.getByRole("region", { name: "Voice mode", exact: true })).toHaveCount(0);
  held.release.resolve();
  await expect(composer(page)).toBeVisible();
  expect(fixture.posts).toEqual([]);
  await page.goBack();
  await expect(page).toHaveURL(`/c/${chat.id}`);
  await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  fixture.response = acceptSpoken(fixture, generic());
  await startVoice(page);
  await voice.say(NATURAL);
  await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
  expect(fixture.posts).toHaveLength(1);
  expectSpokenPost(fixture, 0, NATURAL, ID);
});

test("raw spoken answers wait for reconnect's authoritative snapshot and are never queued for replay", async ({ page, fixture }) => {
  fixture.voice = true;
  const voice = await mockVoice(page);
  await openChat(page);
  await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  await startVoice(page);
  const transcript = voice.holdTranscript();
  await voice.say(NATURAL);
  await transcript.arrived.promise;
  await connection(page, "disconnect");
  transcript.release.resolve();
  const notice = page.getByText("Reconnect and synchronize the conversation before sending this answer.", { exact: true });
  await expect(notice).toBeVisible();
  await expect(voiceStatus(page)).toHaveText("Listening");
  expect(fixture.posts).toEqual([]);

  const snapshot = { arrived: deferred(), release: deferred() };
  fixture.nextSnapshot = snapshot;
  await connection(page, "open");
  await snapshot.arrived.promise;
  await voice.say("Please use the careful pace with an example and both topics on Tuesday.");
  await expect.poll(() => voice.transcriptions).toBe(2);
  await expect(voiceStatus(page)).toHaveText("Listening");
  await expect(notice).toBeVisible();
  expect(fixture.posts).toEqual([]);
  snapshot.release.resolve();
  await page.getByRole("button", { name: "End voice mode", exact: true }).click();
  await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  expect(fixture.posts).toEqual([]);
  fixture.response = acceptSpoken(fixture, generic());
  await startVoice(page);
  await voice.say(NATURAL);
  await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
  expect(fixture.posts).toHaveLength(1);
  expectSpokenPost(fixture, 0, NATURAL, ID);
});

test("a disconnect in the transcript-delivery task blocks raw speech without waiting for a render", async ({ page, fixture }) => {
  fixture.voice = true;
  const voice = await mockVoice(page);
  await openChat(page);
  await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  await startVoice(page);
  // Deliver the SSE error from inside the transcript's JSON continuation, not in a
  // separate Playwright task that would give React a chance to render disconnected state.
  await page.evaluate(() => {
    const fetch = window.fetch.bind(window);
    window.fetch = async (input, init) => {
      const response = await fetch(input, init);
      if (input === "/api/transcribe") {
        const json = response.json.bind(response);
        response.json = async () => {
          const data: unknown = await json();
          window.fetch = fetch;
          (window as unknown as { confirmationEvents: { disconnect: () => void } }).confirmationEvents.disconnect();
          return data;
        };
      }
      return response;
    };
  });
  await voice.say(NATURAL);
  await expect(page.getByText("Reconnect and synchronize the conversation before sending this answer.", { exact: true })).toBeVisible();
  await expect(voiceStatus(page)).toHaveText("Listening");
  expect(voice.transcriptions).toBe(1);
  expect(fixture.posts).toEqual([]);
});

test("a completed clarification stales the old form and the next raw utterance binds the fresh widget", async ({ page, fixture }) => {
  fixture.voice = true;
  const voice = await mockVoice(page);
  const original = generic();
  // A clarification may change only the spoken question, never the required fields/options.
  const fresh = generic({ id: "widget-clarification", prompt: "Which format did you mean?", spec: {
    ...original.spec!, spoken: "Which format did you mean?",
  } });
  fixture.response = async (route, posted) => {
    if (fixture.posts.length > 1) return acceptSpoken(fixture, fresh, answers)(route, posted);
    const requestId = String(posted.body.request_id);
    fixture.messages = [genericMessage({ state: "stale", revision: 2, reason: "superseded" }),
      message({ id: requestId, role: "user", text: String(posted.body.text), created_at_ms: chat.created_at_ms + 1, widget: undefined }),
      message({ id: `reply:${requestId}`, text: fresh.prompt, created_at_ms: chat.created_at_ms + 2, widget: fresh })];
    await route.fulfill({ json: { messages: fixture.messages } });
  };
  await openChat(page);
  await expect(panel(page).getByRole("button", { name: "Careful", exact: true })).toBeEnabled();
  const originalFormText = await panel(page).getByRole("form").innerText();
  await startVoice(page);
  const ambiguous = "I'd like that one, please.";
  await voice.say(ambiguous);
  await expect(panel(page)).toHaveCount(2);
  await expect(panel(page).first().getByRole("status")).toHaveText("This question is no longer active.");
  await expect(panel(page).last().getByText(fresh.spec!.spoken, { exact: true })).toBeVisible();
  await expect(voiceStatus(page)).toHaveText("Listening");
  expectSpokenPost(fixture, 0, ambiguous, ID);
  await expect(page.locator(".row.user .bubble")).toHaveText(ambiguous);
  expect((fixture.messages.at(-1)!.widget as Widget).spec).toEqual({ ...original.spec!, spoken: fresh.spec!.spoken });
  await expect.poll(() => panel(page).last().getByRole("form").innerText()).toBe(originalFormText);
  const clarificationSpeech = `/api/chats/${chat.id}/messages/reply:${fixture.posts[0].body.request_id}/speech`;
  expect(voice.speechRequests).toEqual([clarificationSpeech]);
  const clarified = "I meant the careful pace with an example, both topics, and Tuesday morning, please.";
  await voice.say(clarified);
  await expect(panel(page).last().getByRole("status")).toHaveText("Answer submitted.");
  await expect(panel(page).first().getByRole("status")).toHaveText("This question is no longer active.");
  await expect(voiceStatus(page)).toHaveText("Listening");
  expect(fixture.posts).toHaveLength(2);
  expectSpokenPost(fixture, 1, clarified, fresh.id);
  expect(fixture.posts[1].body.request_id).not.toBe(fixture.posts[0].body.request_id);
  expect(voice.speechRequests).toEqual([clarificationSpeech,
    `/api/chats/${chat.id}/messages/reply:${fixture.posts[1].body.request_id}/speech`,
  ]);
  const resolvedForm = panel(page).last();
  await expect(resolvedForm.getByRole("button", { name: "Careful", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(resolvedForm.getByRole("radio", { name: "Example", exact: true })).toBeChecked();
  await expect(resolvedForm.getByRole("checkbox", { name: "Setup", exact: true })).toBeChecked();
  await expect(resolvedForm.getByRole("checkbox", { name: "Testing", exact: true })).toBeChecked();
  await expect(resolvedForm.getByRole("textbox", { name: /^Preferred time(?: \(required\))?$/ })).toHaveValue(answers.time);
  await page.getByRole("button", { name: "End voice mode", exact: true }).click();
  await page.reload();
  await expect(panel(page).first().getByRole("status")).toHaveText("This question is no longer active.");
  await expect(panel(page).last().getByRole("status")).toHaveText("Answer submitted.");
  await expectSavedAnswers(panel(page).last(), "Understood from voice");
  await expect(page.locator(".row.user .bubble")).toHaveText(ambiguous);
  expect(fixture.posts).toHaveLength(2);
});


for (const state of ["pending", "resolved"] as const) {
  test(`a legacy version-1 ${state} widget survives fallback growth, reload, and the next message`, async ({ page, fixture }) => {
    const oldSpec: WidgetSpec = { spoken: "p".repeat(1800), components: Array.from({ length: 12 }, (_, index) => ({ type: "text_input", id: `f${index}`, label: "L".repeat(100) })) };
    const prompt = legacyWidgetFallback(oldSpec);
    const outcomeBytes = (fallback_text: string) => Buffer.byteLength(JSON.stringify({ type: "widget", version: 1, fallback_text }));
    expect(outcomeBytes(prompt)).toBeLessThanOrEqual(4096);
    expect(outcomeBytes(widgetFallback(oldSpec))).toBeGreaterThan(4096);
    const value = Object.fromEntries(Array.from({ length: 12 }, (_, index) => [`f${index}`, `Answer ${index}`]));
    fixture.messages = [message({ text: prompt, widget: generic({ spec: oldSpec, prompt, state, revision: state === "resolved" ? 2 : 1,
      response: state === "resolved" ? { request_id: "legacy-request", value, source: "voice", user_message_id: "legacy-user", reply_message_id: "legacy-reply" } : null,
    }) })];
    await openChat(page);
    await expect(panel(page).getByRole("textbox")).toHaveCount(12);
    if (state === "pending") {
      await expect(panel(page).getByRole("textbox").first()).toBeEnabled();
      await expect(panel(page).getByRole("button", { name: "Submit answers" })).toBeEnabled();
    } else {
      await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
      for (let index = 0; index < 12; index++) {
        await expect(panel(page).getByRole("textbox").nth(index)).toHaveValue(`Answer ${index}`);
        await expect(panel(page).getByRole("textbox").nth(index)).toBeDisabled();
      }
    }
    await page.reload();
    await expect(panel(page).getByRole("textbox")).toHaveCount(12);
    expect(fixture.posts).toEqual([]);
    const next = "Tell me about the next step.";
    await composer(page).fill(next);
    await composer(page).press("Enter");
    await expect.poll(() => fixture.posts.length).toBe(1);
    expect(fixture.posts[0].body).not.toHaveProperty("confirmation_id");
    expect(fixture.posts[0].body.text).toBe(next);
    if (state === "resolved") {
      await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
      await expect(panel(page).getByRole("textbox").first()).toHaveValue("Answer 0");
      await expect(panel(page).getByRole("textbox").first()).toBeDisabled();
    }
  });
}


test("clicked JSON answers disappear entirely while frozen choices survive scrolling, reload, and reopening", async ({ page, fixture }, testInfo) => {
  await openChat(page);
  await fillAnswers(page);
  await panel(page).getByRole("button", { name: "Submit answers", exact: true }).click();
  await expectSavedAnswers(panel(page));
  const raw = JSON.stringify(answers);
  expect(fixture.messages.find((row) => row.role === "user")?.text).toBe(raw);
  await expect(page.locator(".row.user")).toHaveCount(0);
  await expect(page.locator(".thread").getByText(raw, { exact: true })).toHaveCount(0);
  await expect(page.locator(".user-actions")).toHaveCount(0);

  // Later conversation pushes the frozen form off screen without losing its receipt.
  const later = message({ id: "later-reply", widget: undefined, text: Array.from({ length: 70 }, (_, i) => `Later explanation line ${i}.`).join("\n\n") });
  fixture.messages.push(later);
  await emit(page, { type: "message", message: later });
  await page.locator(".thread").evaluate((element) => { element.scrollTop = element.scrollHeight; });
  await panel(page).getByText("Submitted answers", { exact: true }).scrollIntoViewIfNeeded();
  await expectSavedAnswers(panel(page));
  await expect(page.locator(".row.user")).toHaveCount(0);
  await page.reload();
  await panel(page).scrollIntoViewIfNeeded();
  await expectSavedAnswers(panel(page));
  await expect(page.locator(".row.user")).toHaveCount(0);
  await expect(page.locator(".user-actions")).toHaveCount(0);

  const navigation = testInfo.project.use.isMobile ? page.locator(".topbar") : page.locator("#chat-sidebar");
  await navigation.getByRole("button", { name: "New chat", exact: true }).click();
  await expect(page).toHaveURL(/\/$/);
  await page.goBack();
  await expect(page).toHaveURL(`/c/${chat.id}`);
  await panel(page).scrollIntoViewIfNeeded();
  await expectSavedAnswers(panel(page));
  await expect(page.locator(".row.user")).toHaveCount(0);
  expect(fixture.posts).toHaveLength(1);
});

test("stored multiline and hostile-looking answers remain complete inert text in the frozen summary", async ({ page, fixture }) => {
  const fullText = `First line\nSecond line with **literal Markdown** and <img src=x onerror=alert(1)>\nhttps://example.com/answer\n${"long readable answer ".repeat(45)}END`;
  const value = { ...answers, topics: [], time: fullText };
  const receipt = { request_id: "stored-text", value, source: "text" as const, user_message_id: "stored-text", reply_message_id: "stored-reply" };
  fixture.messages = [genericMessage({ state: "resolved", revision: 3, response: receipt }), message({
    id: "stored-text", role: "user", widget: undefined, text: JSON.stringify(value),
    confirmation_response: { widget_id: ID, value, source: "text" },
  })];
  for (const reopen of [false, true]) {
    if (reopen) await page.reload();
    else await openChat(page);
    await expectSavedAnswers(panel(page), "Submitted answers", ["None"], fullText);
    const entered = summary(panel(page)).locator("dd").nth(3);
    expect(await entered.textContent()).toBe(fullText);
    await expect(entered).toHaveCSS("white-space", "pre-wrap");
    await expect(summary(panel(page)).locator("img, a, strong, iframe, script")).toHaveCount(0);
    await expect(page.locator(".row.user")).toHaveCount(0);
  }
  expect(fixture.posts).toEqual([]);
});

test("answer-like JSON and unsupported or conflicting receipt metadata fail visible", async ({ page, fixture }) => {
  const visible: string[] = [];
  fixture.messages = [];
  const add = (name: string, alter: (owner: WireMessage, user: WireMessage) => WireMessage[]) => {
    const value = { ...answers, time: name };
    const requestId = `answer-${visible.length}`;
    const id = `visible-widget-${visible.length}`;
    const owner = message({ id: `question-${visible.length}`, widget: generic({ id, state: "resolved", revision: 3, response: {
      request_id: requestId, value, source: "button", user_message_id: requestId, reply_message_id: `reply:${requestId}`,
    } }) });
    const user = message({ id: requestId, role: "user", widget: undefined, text: JSON.stringify(value),
      confirmation_response: { widget_id: id, value, source: "button" } });
    visible.push(user.text);
    fixture.messages.push(...alter(owner, user));
  };
  add("marker without a widget", (_owner, user) => [user]);
  add("pending question", (owner, user) => [{ ...owner, widget: { ...owner.widget as Widget, state: "pending", response: null } }, user]);
  add("unresolved answer", (owner, user) => [{ ...owner, widget: { ...owner.widget as Widget, state: "unresolved" } }, user]);
  add("unknown widget version", (owner, user) => [{ ...owner, widget: { ...owner.widget as Widget, version: 2 } }, user]);
  add("invalid stored answer", (owner, user) => [{ ...owner, widget: { ...owner.widget as Widget, response: { ...(owner.widget as Widget).response!, value: { ...answers, pace: "not-an-option" } } } }, user]);
  add("request link disagrees", (owner, user) => [ { ...owner, widget: { ...owner.widget as Widget, response: { ...(owner.widget as Widget).response!, request_id: "another-request" } } }, user]);
  add("marker points elsewhere", (owner, user) => [owner, { ...user, confirmation_response: { ...user.confirmation_response!, widget_id: "unrelated-widget" } }]);
  add("marker source disagrees", (owner, user) => [owner, { ...user, confirmation_response: { ...user.confirmation_response!, source: "voice" } }]);
  add("marker value disagrees", (owner, user) => [owner, { ...user, confirmation_response: { ...user.confirmation_response!, value: answers } }]);
  add("conflicted question", (owner, user) => [{ ...owner, widgetConflict: true }, user]);
  add("cross-chat receipt", (owner, user) => [{ ...owner, chat_id: "another-chat" }, user]);
  add("incomplete user answer", (owner, user) => [owner, { ...user, status: "pending" }]);
  add("answer with a file", (owner, user) => [owner, { ...user, attachments: [{ path: "notes.txt", size: 5 }] }]);
  add("ordinary JSON without a receipt", (_owner, user) => [{ ...user, confirmation_response: undefined }]);
  add("two incompatible receipts", (owner, user) => [owner, { ...owner, id: "conflicting-question", widget: generic({ id: "other-receipt", state: "resolved", revision: 3, response: {
    ...(owner.widget as Widget).response!, value: { ...answers, pace: "quick" },
  } }) }, user]);
  await openChat(page);
  await expect(page.locator(".row.user .bubble")).toHaveText(visible);
  await expect(page.locator(".user-actions").getByRole("button", { name: "Copy", exact: true })).toHaveCount(visible.length);
  await page.reload();
  await expect(page.locator(".row.user .bubble")).toHaveText(visible);
  expect(fixture.posts).toEqual([]);
});

test("legacy unmarked answers hide with a resolved receipt but identical ordinary JSON stays visible", async ({ page, fixture }) => {
  fixture.messages = [resolved("legacy-user"), message({ id: "legacy-user", role: "user", text: JSON.stringify(answers), widget: undefined }),
    message({ id: "ordinary-json", role: "user", text: JSON.stringify(answers), widget: undefined })];
  await openChat(page);
  await expect(page.locator(".row.user")).toHaveCount(1);
  await expect(page.locator(".row.user .bubble")).toHaveText(JSON.stringify(answers));
  await page.reload();
  await expect(page.locator(".row.user")).toHaveCount(1);
  expect(fixture.posts).toEqual([]);
});


const defaultQuestion = (defaultValue = "Tuesday morning", id = ID) => genericMessage({ id, spec: {
  spoken: "When should we meet?", components: [{ type: "group", label: "Meeting", components: [
    { type: "text_input", id: "time", label: "Preferred time", default_value: defaultValue },
    { type: "text_input", id: "note", label: "Note" },
  ] }],
} });

for (const edit of [false, true]) {
  test(`nested text defaults are editable starting values and submit ${edit ? "edited" : "unchanged"} text only on request`, async ({ page, fixture }) => {
    const initial = defaultQuestion();
    fixture.messages = [initial];
    await openChat(page);
    const form = panel(page);
    const time = form.getByRole("textbox", { name: /^Preferred time/ });
    const note = form.getByRole("textbox", { name: /^Note/ });
    await expect(time).toHaveValue("Tuesday morning");
    await expect(note).toHaveValue("");
    expect(fixture.posts).toEqual([]);
    await form.getByRole("button", { name: "Submit answers", exact: true }).click();
    expect(fixture.posts).toEqual([]); // An unfilled field without a default still blocks submission.
    const value = edit ? "Wednesday afternoon" : "Tuesday morning";
    if (edit) {
      await time.fill("");
      await expect(time).toHaveValue("");
      await note.fill("Bring notes");
      await form.getByRole("button", { name: "Submit answers", exact: true }).click();
      expect(fixture.posts).toEqual([]); // Clearing never restores the default.
      await time.fill(value);
    } else await note.fill("Bring notes");
    await emit(page, { type: "message", message: structuredClone(initial) });
    await emit(page, { type: "lagged" });
    await expect(time).toHaveValue(value);
    await expect(note).toHaveValue("Bring notes");
    await form.getByRole("button", { name: "Submit answers", exact: true }).click();
    await expect(form.getByRole("status")).toHaveText("Answer submitted.");
    expect(fixture.posts).toEqual([{
      path: `/api/chats/${chat.id}/widgets/${ID}/responses`,
      body: { request_id: expect.any(String), value: { time: value, note: "Bring notes" } },
    }]);
    await expect(time).toHaveValue(value);
    await expect(summary(form).locator("dd")).toHaveText([value, "Bring notes"]);
    await page.reload();
    await expect(time).toHaveValue(value); // Stored answers beat defaults on remount too.
    await expect(time).toBeDisabled();
    await expect(summary(form).locator("dd")).toHaveText([value, "Bring notes"]);
    expect(fixture.posts).toHaveLength(1);
  });
}

test("multiline defaults remain complete inert editable text, including on pending reload", async ({ page, fixture }) => {
  const literal = "First line\n<img src=x onerror=alert(1)>\nLast line";
  fixture.messages = [defaultQuestion(literal)];
  await openChat(page);
  const form = panel(page);
  const time = form.getByRole("textbox", { name: /^Preferred time/ });
  await expect(time).toHaveValue(literal);
  await expect(time).toHaveJSProperty("tagName", "TEXTAREA");
  await expect(form.locator("img, script")).toHaveCount(0);
  await time.fill("An unsent edit");
  await page.reload();
  await expect(time).toHaveValue(literal);
  expect(fixture.posts).toEqual([]);
  await form.getByRole("textbox", { name: /^Note/ }).fill("Reviewed");
  await form.getByRole("button", { name: "Submit answers", exact: true }).click();
  await expect(form.getByRole("status")).toHaveText("Answer submitted.");
  expect(fixture.posts[0].body.value).toEqual({ time: literal, note: "Reviewed" });
  await expect(time).toHaveValue(literal);
  await expect(time).toBeDisabled();
  await expect(summary(form).locator("dd")).toHaveText([literal, "Reviewed"]);
});

test("a replacement widget initializes its own default rather than retaining the old edit", async ({ page, fixture }) => {
  fixture.messages = [defaultQuestion()];
  await openChat(page);
  const time = panel(page).getByRole("textbox", { name: /^Preferred time/ });
  await time.fill("An old edit");
  const previous = defaultQuestion();
  previous.widget = { ...previous.widget!, state: "stale", revision: 2, reason: "superseded" };
  const replacement = { ...defaultQuestion("Friday", "replacement-widget"), id: "replacement-reply" };
  fixture.messages = [previous, replacement];
  await emit(page, { type: "message", message: previous });
  await emit(page, { type: "message", message: replacement });
  await expect(panel(page).last().getByRole("textbox", { name: /^Preferred time/ })).toHaveValue("Friday");
  expect(fixture.posts).toEqual([]);
});
