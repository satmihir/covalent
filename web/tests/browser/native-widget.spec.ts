import type { Locator, Page } from "@playwright/test";
import { chat, connection, emit, expect, message, openChat, test, widget } from "./confirmation-fixtures";

// Exercise the actual nativeApp detection and App/Thread renderer. This is a
// bridge simulation, not an installed iOS binary or a background audio test.
const spec = {
  spoken: "Choose your explanation preferences.",
  components: [{ type: "group", label: "Preferences", components: [
    { type: "buttons", id: "environment", label: "Environment", options: [
      { value: "staging", label: "Staging" }, { value: "production", label: "Production" },
    ] },
    { type: "single_choice", id: "tone", label: "Tone", options: [
      { value: "friendly", label: "Friendly" }, { value: "formal", label: "Formal" },
    ] },
    { type: "multi_choice", id: "extras", label: "Extras", options: [
      { value: "examples", label: "Examples" }, { value: "sources", label: "Sources" },
    ] },
    { type: "text_input", id: "topic", label: "Topic" },
  ] }],
};
const question = () => message({ widget: widget({ type: "widget", id: "native-widget", spec }), text: spec.spoken });
const panel = (page: Page) => page.locator("section.confirmation");

async function activate(page: Page, control: Locator) {
  if (await page.evaluate(() => navigator.maxTouchPoints > 0)) await control.tap();
  else await control.click();
}

async function fill(page: Page) {
  const form = panel(page);
  await activate(page, form.getByRole("button", { name: "Staging", exact: true }));
  await form.getByRole("radio", { name: "Friendly", exact: true }).check();
  await form.getByRole("checkbox", { name: "Examples", exact: true }).check();
  await form.getByRole("textbox", { name: /^Topic/ }).fill("Rust");
}

test.beforeEach(async ({ page, fixture }) => {
  fixture.messages = [question()];
  await page.addInitScript(() => {
    const calls: unknown[] = [];
    Object.defineProperty(window, "webkit", { value: { messageHandlers: { covalent: {
      postMessage(body: unknown) { calls.push(body); },
    } } } });
    Object.defineProperty(window, "nativeCalls", { value: calls });
  });
});

test("native host renders all generic fields from GET and submits the same structured click answer", async ({ page, fixture }) => {
  await openChat(page);
  await expect(panel(page).getByRole("group", { name: "Preferences", exact: true })).toBeVisible();
  await fill(page);
  await activate(page, panel(page).getByRole("button", { name: "Submit answers", exact: true }));
  await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
  expect(fixture.posts).toEqual([{
    path: `/api/chats/${chat.id}/widgets/native-widget/responses`,
    body: { request_id: expect.any(String), value: { environment: "staging", tone: "friendly", extras: ["examples"], topic: "Rust" } },
  }]);
  // The next ordinary message still uses the normal page transport.
  await page.getByRole("textbox", { name: "Message", exact: true }).fill("Thanks");
  await activate(page, page.getByRole("button", { name: "Send message", exact: true }));
  await expect.poll(() => fixture.posts.length).toBe(2);
  expect(fixture.posts[1]).toMatchObject({ path: `/api/chats/${chat.id}/messages`, body: { text: "Thanks", spoken: false } });
});

test("native host accepts full-message SSE widget metadata after a pending preview", async ({ page, fixture }) => {
  fixture.messages = [message({ text: "", status: "pending", widget: undefined })];
  await openChat(page);
  await expect(panel(page)).toHaveCount(0);
  fixture.messages = [question()];
  await emit(page, { type: "message", message: question() });
  await expect(panel(page).getByRole("button", { name: "Staging", exact: true })).toBeEnabled();
  await fill(page);
  await activate(page, panel(page).getByRole("button", { name: "Submit answers", exact: true }));
  await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
});

test("native host resynchronizes a missed widget on reconnect before enabling taps", async ({ page, fixture }) => {
  fixture.messages = [message({ text: "Earlier reply", widget: undefined })];
  await openChat(page);
  await expect(panel(page)).toHaveCount(0);
  await connection(page, "disconnect");
  fixture.messages = [question()];
  await connection(page, "open");
  await expect(panel(page).getByRole("button", { name: "Staging", exact: true })).toBeEnabled();
});

test("native voice intentionally disables the form and ending voice restores it without losing selections", async ({ page, fixture }) => {
  fixture.voice = true;
  await openChat(page);
  await fill(page);
  await activate(page, page.getByRole("button", { name: "Start voice mode", exact: true }));
  await expect(panel(page).getByRole("status")).toContainText("Leave voice mode to use the form");
  for (const control of await panel(page).locator("button, input").all()) await expect(control).toBeDisabled();
  expect(await page.evaluate(() => Reflect.get(window, "nativeCalls"))).toContainEqual({ voice: chat.id });
  expect(fixture.posts).toEqual([]);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent("covalent-voice-ended", { detail: null })));
  await expect(panel(page).getByRole("button", { name: "Staging", exact: true })).toBeEnabled();
  await expect(panel(page).getByRole("button", { name: "Staging", exact: true })).toHaveAttribute("aria-pressed", "true");
  await expect(panel(page).getByRole("textbox", { name: /^Topic/ })).toHaveValue("Rust");
  await activate(page, panel(page).getByRole("button", { name: "Submit answers", exact: true }));
  await expect(panel(page).getByRole("status")).toHaveText("Answer submitted.");
});

test("native host preserves plain text rather than silently rendering unknown schema versions", async ({ page, fixture }) => {
  fixture.messages = [message({ text: "Spoken fallback remains readable.", widget: widget({ type: "widget", version: 2, spec }) })];
  await openChat(page);
  await expect(panel(page)).toHaveCount(0);
  await expect(page.getByText("Spoken fallback remains readable.", { exact: true })).toBeVisible();
  expect(fixture.posts).toEqual([]);
});
