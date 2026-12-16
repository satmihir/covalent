import type { Page } from "@playwright/test";
import {
  askLive, chat, composer, connection, deferred, emit, expect, message, openChat, test, widget,
  type Widget,
} from "./confirmation-fixtures";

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


for (const scenario of [
  {
    name: "option IDs take precedence over other labels in a bound typed answer",
    spec: { spoken: "Choose a pace.", components: [{ ...components[1], options: [
      { value: "quick", label: "Careful" }, { value: "careful", label: "Quick" },
    ] }] },
    text: "QUICK!", value: { pace: "quick" },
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
      } } }), message({ id: requestId, role: "user", text: scenario.text, widget: undefined }), message({ id: `reply:${requestId}`, text: "Got it.", widget: undefined })];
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
  });
}
