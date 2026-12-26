import type { Page } from "@playwright/test";
import type { Job, Message, Pointer, ServerEvent } from "../../src/api";
import { expect, existingChat, test } from "./fixtures";

const start = Date.now() - 4 * 60_000 - 5000;
const job = (over: Partial<Job>): Job => ({
  id: "job-1", chat_id: existingChat.id, message_id: "reply-1", session_id: "00112233aabbccdd", backend: "re:agent",
  name: "faster-start", repo: "me/edge-cache", title: "Find why cold starts are slow and fix it", state: "working",
  doing: null, done: null, total: null, action: null, result: null, evidence: null, note: null, git: null,
  notice_id: null, has_reply: false, started_at_ms: start, ended_at_ms: null, ...over,
});
const message = (id: string, role: Message["role"], text: string): Message => ({
  id, chat_id: existingChat.id, role, text, status: "complete", reason: null, created_at_ms: start,
  sources: [], images: [], activity: [], attachments: [],
});
const asked = [
  message("ask-1", "user", "Cold starts in edge-cache feel slow. Find out why and fix it."),
  message("reply-1", "assistant", "On it."),
];

/** open shows the chat with an event stream the test can write to. */
async function open(page: Page, messages: Message[], jobs: Job[], pointers: Pointer[] = []) {
  await page.addInitScript(() => {
    class Stream extends EventTarget {
      onopen: (() => void) | null = null;
      onmessage: ((e: MessageEvent) => void) | null = null;
      constructor() {
        super();
        (window as unknown as { emit: (data: string) => void }).emit = (data) => this.onmessage?.(new MessageEvent("message", { data }));
        setTimeout(() => this.onopen?.());
      }
      close() {}
    }
    window.EventSource = Stream as unknown as typeof EventSource;
  });
  await page.route(`**/api/chats/${existingChat.id}`, (route) => route.fulfill({ json: { chat: existingChat, messages, previews: {}, jobs, pointers } }));
  await page.goto(`/c/${existingChat.id}`);
}
const emit = (page: Page, event: ServerEvent) =>
  page.evaluate((data) => (window as unknown as { emit: (data: string) => void }).emit(data), JSON.stringify(event));

test("a card follows its job from start to ending without a reload", async ({ page }, info) => {
  await open(page, asked, [job({})]);
  const card = page.getByRole("article", { name: /cold starts/ });
  await expect(card).toContainText("Getting started");
  await expect(card).toContainText("Working for 4 min");
  await emit(page, { type: "job", job: job({ action: "Running cargo bench cold_start" }) });
  await expect(card.locator(".job-line")).toHaveText("Running cargo bench cold_start");
  await emit(page, { type: "job", job: job({ doing: "Timing starts from an empty disk", done: 3, total: 5, action: "Running cargo bench cold_start" }) });
  await expect(card).toContainText("3 of 5 done");
  await expect(card.getByRole("link", { name: "Watch live" })).toHaveAttribute("href", "/s/00112233aabbccdd");
  await page.screenshot({ path: info.outputPath("working.png") });

  await emit(page, { type: "job", job: job({ chat_id: "another", title: "Another chat's cold starts" }) });
  await emit(page, { type: "admitted", chat_id: existingChat.id, messages: [message("notice-1", "notice", "re:agent session faster-start reports: Done.")] });
  await emit(page, { type: "job", job: job({
    state: "finished", ended_at_ms: start + 12 * 60_000, result: "Cold starts take 1.0 s instead of 2.1 s.",
    evidence: "Five timed runs from an empty disk, before and after.", notice_id: "notice-1", has_reply: true,
    git: { branch: "faster-start", commits_ahead_of_default_branch: 2, uncommitted_files: 0, pushed: true, pull_request: { url: "https://github.com/me/edge-cache/pull/7", number: 7, state: "OPEN", title: "x" } },
  }) });
  await expect(page.getByRole("article")).toHaveCount(1);
  await expect(card).toContainText("Finished in 12 min");
  await expect(card).toContainText("Cold starts take 1.0 s instead of 2.1 s.");
  await expect(card).toContainText("2 commits, pushed");
  await expect(card.getByRole("link", { name: "Pull request 7" })).toBeVisible();
  await expect(card.getByRole("button", { name: "Stop" })).toHaveCount(0);
  // The card already says what the notice would.
  await expect(page.locator(".session-notice")).toHaveCount(0);
  await page.screenshot({ path: info.outputPath("finished.png") });

  await page.route("**/coding-replies/notice-1", (route) => route.fulfill({ json: { text: "The whole story." } }));
  await card.getByRole("button", { name: "Full reply" }).click();
  await expect(page.getByRole("dialog")).toContainText("The whole story.");
  await expect.poll(() => page.evaluate(() => localStorage.getItem("covalent.coding-reply-read.notice-1"))).toBe("1");
});

test("Stop acts on one click and a refusal can be tried again", async ({ page }) => {
  await open(page, asked, [job({})]);
  let calls = 0;
  await page.route("**/jobs/job-1/stop", (route) =>
    ++calls === 1 ? route.fulfill({ status: 409, json: { error: "not_stopped", message: "It could not be reached." } }) : route.fulfill({ json: {} }));
  const card = page.getByRole("article");
  await card.getByRole("button", { name: "Stop" }).click();
  await expect(card.getByRole("alert")).toHaveText("It could not be reached.");
  await card.getByRole("button", { name: "Stop" }).click();
  await expect(card.getByRole("button", { name: "Stopping…" })).toBeDisabled();
  await expect(card.getByRole("alert")).toHaveCount(0);
  await emit(page, { type: "job", job: job({ state: "stopped", ended_at_ms: start + 5 * 60_000 }) });
  await expect(card).toContainText("Stopped after 5 min");
  expect(calls).toBe(2);
});

test("once the chat moves on, a short line points back to the ended card", async ({ page }, info) => {
  const messages = [...asked, message("ask-2", "user", "Meanwhile, what is an LSM tree?"), message("reply-2", "assistant", "A way to store sorted data.\n\n".repeat(30)), message("notice-1", "notice", "re:agent session faster-start ended with failed: x")];
  await open(page, messages, [job({ state: "failed", ended_at_ms: start + 60_000, note: "ended with failed: the model was not available", notice_id: "notice-1" })]);
  await expect(page.locator(".session-notice")).toContainText("Find why cold starts are slow and fix it: failed");
  await page.locator(".session-notice").getByRole("button", { name: "Show" }).click();
  await expect(page.getByRole("article")).toBeInViewport();
  await page.screenshot({ path: info.outputPath("failed.png") });
});


test("a waiting card answers without waiting for an event and keeps its chart when ended", async ({ page }, info) => {
  const question = {
    id: "q1", text: "Which approach?", options: [{ label: "Fast", cost: "More memory" }, { label: "Small", cost: null }],
    state: "open" as const, answer: null, asked_at_ms: start, answered_at_ms: null,
  };
  const chart = { title: "Timing", kind: "attempts" as const, unit: "ms", goal: 10, points: [
    { label: "Start", value: 20, outcome: "kept" as const, note: null },
  ] };
  const waiting = job({ state: "waiting", question, charts: [chart], done: 1, total: 2 });
  await open(page, asked, [waiting]);
  const card = page.getByRole("article");
  await expect(card).toContainText("Needs you");
  await expect(card).not.toContainText("Working for");
  await expect(card.getByRole("button", { name: "Stop" })).toBeVisible();
  await expect(card.getByRole("link", { name: "See the work" })).toHaveAttribute("href", "/j/job-1");
  await expect(card.getByRole("img", { name: "Timing" })).toBeVisible();
  await page.screenshot({ path: info.outputPath("question.png") });
  const answered = { ...question, state: "answered" as const, answer: "Fast", answered_at_ms: Date.now() };
  await page.route("**/jobs/job-1/answer", route => route.fulfill({ json: { job: { ...waiting, question: answered } } }));
  await card.getByRole("button", { name: /Fast/ }).click();
  await expect(card).toContainText("You chose Fast");
  await expect(card).not.toContainText("Needs you");
  await emit(page, { type: "job", job: job({ state: "finished", ended_at_ms: start + 60000, question: answered, charts: [chart], result: "Done." }) });
  await expect(card).toContainText("Done.");
  await expect(card).toContainText("You chose Fast");
  await expect(card.getByRole("img", { name: "Timing" })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
});


test("a custom answer takes focus and a withdrawn question leaves no gap", async ({ page }) => {
  const question = { id: "q1", text: "Which approach?", options: [{ label: "Fast", cost: null }, { label: "Small", cost: null }], state: "open" as const, answer: null, asked_at_ms: start, answered_at_ms: null };
  await open(page, asked, [job({ question })]);
  const card = page.getByRole("article");
  await card.getByRole("button", { name: "Something else" }).click();
  await expect(card.getByRole("textbox", { name: "Your answer" })).toBeFocused();
  await emit(page, { type: "job", job: job({ state: "failed", ended_at_ms: Date.now(), question: { ...question, state: "withdrawn" } }) });
  await expect(card.locator(".job-question")).toHaveCount(0);
  const danger = await page.evaluate(() => {
    const sample = document.createElement("span");
    sample.style.color = "var(--danger)";
    document.body.append(sample);
    const color = getComputedStyle(sample).color;
    sample.remove();
    return color;
  });
  await expect(card.locator(".job-state")).toHaveCSS("color", danger);
  await emit(page, { type: "job", job: job({ state: "lost", ended_at_ms: Date.now() }) });
  await expect(card.locator(".job-state")).toHaveCSS("color", danger);
});


test("a compact chart says where it started and what was last tried", async ({ page }) => {
  const chart = { title: "Lookup time", kind: "attempts" as const, unit: "ms", goal: 200, points: [
    { label: "Start", value: 420, outcome: "kept" as const, note: null },
    { label: "Try", value: 310, outcome: "kept" as const, note: null },
    { label: "Try again", value: 240, outcome: "kept" as const, note: null },
    { label: "Choice", value: 148, outcome: "open" as const, note: null },
  ] };
  const current = job({ title: "Faster memory lookup", doing: "Trying idea 4 of 5", done: 4, total: 5, left: { low_ms: 6 * 60000, high_ms: 6 * 60000, at_ms: Date.now(), slipped: false }, charts: [chart] });
  await page.setViewportSize({ width: 390, height: 860 });
  await open(page, asked, [current]);
  const card = page.getByRole("article");
  await expect(card).toContainText("420 ms at the start");
  await expect(card).toContainText("Latest attempt: 148 ms");
  await expect(card.locator(".job-status-line")).toContainText(/About 6 min left.*Trying idea 4/);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
});


test("job updates do not pull a reader away from earlier chat", async ({ page }) => {
  const long = [...asked, ...Array.from({ length: 16 }, (_, i) => message(`later-${i}`, "assistant", `Later message ${i}: ${"words ".repeat(60)}`))];
  await open(page, long, [job({})]);
  const thread = page.locator(".thread");
  await thread.evaluate(el => { el.scrollTop = 0; el.dispatchEvent(new Event("scroll")); });
  await emit(page, { type: "job", job: job({ doing: "A long update ".repeat(30) }) });
  await expect(page.getByRole("article")).toContainText("A long update");
  expect(await thread.evaluate(el => el.scrollTop)).toBe(0);
});


test("an offline answer stays available to try again", async ({ page }) => {
  const question = { id: "q1", text: "Which approach?", options: [{ label: "Fast", cost: null }, { label: "Small", cost: null }], state: "open" as const, answer: null, asked_at_ms: start, answered_at_ms: null };
  await open(page, asked, [job({ question })]);
  await page.route("**/jobs/job-1/answer", route => route.abort("internetdisconnected"));
  const card = page.getByRole("article");
  await card.getByRole("button", { name: "Fast" }).click();
  await expect(card.getByRole("alert")).toHaveText("Covalent could not be reached. Check your connection and try again.");
  await expect(card.getByRole("button", { name: "Fast" })).toBeEnabled();
  await expect(card).toContainText("Needs you");
});


test("a custom answer grows, keeps newlines and sends only on plain Enter", async ({ page }) => {
  const question = { id: "q1", text: "Which approach?", options: [{ label: "Fast", cost: null }, { label: "Small", cost: null }], state: "open" as const, answer: null, asked_at_ms: start, answered_at_ms: null };
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, asked, [job({ question })]);
  const card = page.getByRole("article");
  let sent: unknown[] = [];
  await page.route("**/jobs/job-1/answer", route => {
    const body = route.request().postDataJSON();
    sent.push(body);
    return route.fulfill({ json: { job: job({ question: { ...question, state: "answered", answer: body.text, answered_at_ms: Date.now() } }) } });
  });
  await card.getByRole("button", { name: "Something else" }).click();
  const field = card.getByRole("textbox", { name: "Your answer" });
  await expect(field).toBeFocused();
  const initialHeight = (await field.boundingBox())!.height;
  const text = "A long answer with more detail. ".repeat(12);
  await field.fill(text);
  await expect.poll(async () => (await field.boundingBox())!.height).toBeGreaterThan(initialHeight);
  expect(await field.evaluate(el => el.scrollHeight <= el.clientHeight)).toBe(true);
  await field.press("Shift+Enter");
  await field.type("Another line");
  await field.evaluate(el => el.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, isComposing: true })));
  expect(sent).toHaveLength(0);
  expect(await field.inputValue()).toBe(`${text}\nAnother line`);
  await field.press("Enter");
  await expect.poll(() => sent.length).toBe(1);
  expect(sent[0]).toEqual({ question_id: "q1", text: `${text}\nAnother line` });
  await expect(card).toContainText("You said:");
});


test("a long written answer stays scrollable and a refusal keeps the words", async ({ page }) => {
  const question = { id: "q1", text: "Which approach?", options: [{ label: "Fast", cost: null }, { label: "Small", cost: null }], state: "open" as const, answer: null, asked_at_ms: start, answered_at_ms: null };
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, asked, [job({ question })]);
  const card = page.getByRole("article");
  const bodies: { question_id: string; text: string }[] = [];
  await page.route("**/jobs/job-1/answer", route => {
    const body = route.request().postDataJSON();
    bodies.push(body);
    if (bodies.length <= 2) return route.fulfill({ status: bodies.length === 1 ? 400 : 413, json: { error: "too_long", message: "The answer is too long. The limit is 10000 bytes." } });
    return route.fulfill({ json: { job: job({ question: { ...question, state: "answered", answer: body.text, answered_at_ms: Date.now() } }) } });
  });
  await card.getByRole("button", { name: "Something else" }).click();
  const field = card.getByRole("textbox", { name: "Your answer" });
  const text = "Long answer with details. ".repeat(1000);
  await field.fill(text);
  await expect(field).toHaveValue(text);
  expect(await field.evaluate(el => el.hasAttribute("maxlength"))).toBe(false);
  expect(await field.evaluate(el => el.scrollHeight > el.clientHeight)).toBe(true);
  expect((await field.boundingBox())!.height).toBeLessThanOrEqual(256);
  const send = card.getByRole("button", { name: "Send answer" });
  await send.click();
  const alert = card.getByRole("alert");
  await expect(alert).toHaveText("The answer is too long. The limit is 10000 bytes.");
  await expect(field).toHaveValue(text);
  await expect(send).toBeEnabled();
  const alertBox = (await alert.boundingBox())!, sendBox = (await send.boundingBox())!;
  expect(sendBox.y + sendBox.height - alertBox.y).toBeLessThan(844);
  await send.click();
  await expect.poll(() => bodies.length).toBe(2);
  await expect(card.getByRole("alert")).toHaveText("The answer is too long. The limit is 10000 bytes.");
  await expect(field).toHaveValue(text);
  expect(bodies).toEqual([{ question_id: "q1", text }, { question_id: "q1", text }]);
  await field.fill("A shorter answer");
  await send.click();
  await expect(card).toContainText("You said: A shorter answer");
  expect(bodies[2]).toEqual({ question_id: "q1", text: "A shorter answer" });
});


test("opening and refusing a written answer keeps its controls in the chat scrollport", async ({ page }) => {
  const question = { id: "q1", text: "Is the extra speed worth more memory?", options: [{ label: "Fast", cost: "More memory" }, { label: "Small", cost: "Less speed" }], state: "open" as const, answer: null, asked_at_ms: start, answered_at_ms: null };
  const chart = { title: "Timing", kind: "attempts" as const, unit: "ms", goal: 200, points: [
    { label: "Start", value: 420, outcome: "kept" as const, note: null },
    { label: "New", value: 148, outcome: "open" as const, note: null },
  ] };
  const conversation = [message("ask-1", "user", "Please improve this."), message("reply-1", "assistant", "Started.\n".repeat(5))];
  await page.route("**/jobs/job-1/answer", route => route.abort("internetdisconnected"));
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 844 });
    await open(page, conversation, [job({ question, charts: [chart] })]);
    const card = page.getByRole("article");
    const thread = page.locator(".thread");
    await card.getByRole("button", { name: "Something else" }).click();
    const field = card.getByRole("textbox", { name: "Your answer" });
    const send = card.getByRole("button", { name: "Send answer" });
    await expect(field).toBeFocused();
    const inside = async (selector: string) => thread.evaluate((el, selector) => {
      const rect = el.querySelector(selector)!.getBoundingClientRect(), bounds = el.getBoundingClientRect();
      return rect.top >= bounds.top && rect.bottom <= bounds.bottom;
    }, selector);
    await expect.poll(() => inside(".ask-custom textarea")).toBe(true);
    await expect.poll(() => inside(".ask-send")).toBe(true);
    await field.fill("Please use the smaller change.");
    await send.click();
    await expect(card.getByRole("alert")).toHaveText("Covalent could not be reached. Check your connection and try again.");
    await expect(field).toHaveValue("Please use the smaller change.");
    await expect.poll(() => inside(".ask-error")).toBe(true);
    await expect.poll(() => inside(".ask-custom textarea")).toBe(true);
    await expect.poll(() => inside(".ask-send")).toBe(true);
  }
});


test("changing estimates do not shift the card's activity or footer on a phone", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const base = job({ doing: "Reading files" });
  await open(page, asked, [base]);
  const card = page.getByRole("article", { name: /cold starts/ });
  const bounds = async () => card.evaluate(el => {
    const box = (node: Element) => { const r = node.getBoundingClientRect(); return [r.x, r.y, r.width, r.height]; };
    return [box(el), box(el.querySelector(".job-line")!), box(el.querySelector("footer")!)];
  });
  await expect(card).toContainText("Too early to guess");
  const first = await bounds();
  for (const [low, high, slipped, words] of [[120000, 240000, false, "About 2 to 4 min left"], [10000, 45000, false, "Under a minute left"], [10000, 45000, true, "Taking longer than expected"]] as const) {
    await emit(page, { type: "job", job: { ...base, left: { low_ms: low, high_ms: high, at_ms: Date.now(), slipped } } });
    await expect(card).toContainText(words);
    expect(await bounds()).toEqual(first);
  }
  await emit(page, { type: "job", job: { ...base, doing: "Reading and checking the migration for compatibility with existing work and every supported configuration" } });
  await expect(card.locator(".job-line")).toContainText("every supported configuration");
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});


test("wide cards keep the time and activity on the same line", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 860 });
  await open(page, asked, [job({ doing: "Reading files", left: { low_ms: 120000, high_ms: 240000, at_ms: Date.now(), slipped: false } })]);
  const card = page.getByRole("article", { name: /cold starts/ });
  await expect(card).toContainText("About 2 to 4 min left");
  const time = await card.locator(".time-summary").boundingBox();
  const activity = await card.locator(".job-line").boundingBox();
  expect(time).not.toBeNull();
  expect(activity).not.toBeNull();
  expect(Math.abs(time!.y - activity!.y)).toBeLessThan(3);
  expect(activity!.x).toBeGreaterThan(time!.x + time!.width);
});


const long = message("reply-2", "assistant", "A way to store sorted data.\n\n".repeat(60));
const pull = { url: "https://github.com/me/edge-cache/pull/7", number: 7, state: "OPEN", status: "running" as const, passed: 3, running: 2, failing: [] };

test("a follow-up goes on in the same card, which moves under the reply that asked for it", async ({ page }, info) => {
  const first = job({ state: "finished", ended_at_ms: start + 60_000, result: "The cache was opened twice.", notice_id: "notice-1", notice_ids: ["notice-1"], closed_at_ms: null });
  const messages = [...asked, message("notice-1", "notice", "re:agent session faster-start reports: Done."), message("ask-2", "user", "Open a PR for it"), message("reply-3", "assistant", "Opening it.")];
  await open(page, messages, [first]);
  await emit(page, { type: "job", job: job({
    message_id: "reply-3", step: "Open a pull request", since_ms: Date.now() - 65_000, notice_ids: ["notice-1"], pull, closed_at_ms: null,
    earlier: [{ ask: "Find why cold starts are slow and fix it", outcome: "The cache was opened twice.", at_ms: start }],
  }) });
  const card = page.getByRole("article");
  await expect(card).toHaveCount(1);
  await expect(card.getByRole("heading")).toHaveText("Find why cold starts are slow and fix it");
  await expect(card.locator(".job-step")).toHaveText("Open a pull request");
  await expect(card).toContainText("Working for 1 min");
  await expect(page.locator(".session-notice")).toHaveCount(0);
  const reply = await page.getByText("Opening it.").boundingBox();
  expect((await card.boundingBox())!.y).toBeGreaterThan(reply!.y);
  await card.getByText("1 earlier step").click();
  await expect(card).toContainText("The cache was opened twice.");
  await page.screenshot({ path: info.outputPath("follow-up.png") });
});

test("a reply that passed something on to work of another chat links to it once", async ({ page }, info) => {
  const title = "Find why cold starts are slow and fix it";
  const to = (message_id: string): Pointer => ({ message_id, job_id: "job-9", title });
  const later = [message("ask-2", "user", "And tell it to add a test"), message("reply-2", "assistant", "Passed that on as well.")];
  await open(page, [...asked, ...later], [], [to("reply-1")]);
  const links = page.getByRole("link", { name: `Passed on to ${title}` });
  await expect(links).toHaveCount(1);
  // It is there as soon as the server says so, once for each reply.
  await emit(page, { type: "pointer", chat_id: existingChat.id, pointer: to("reply-2") });
  await emit(page, { type: "pointer", chat_id: existingChat.id, pointer: to("reply-2") });
  await emit(page, { type: "pointer", chat_id: "another", pointer: { ...to("reply-1"), job_id: "job-8" } });
  await expect(links).toHaveCount(2);
  await expect(page.getByRole("article")).toHaveCount(0);
  for (const link of await links.all()) await expect(link).toHaveAttribute("href", "/j/job-9");
  const y = async (at: ReturnType<Page["getByText"]>) => (await at.boundingBox())!.y;
  expect(await y(links.first())).toBeGreaterThan(await y(page.getByText("On it.")));
  expect(await y(links.first())).toBeLessThan(await y(page.getByText("And tell it to add a test")));
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(links.last()).toBeInViewport();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await page.screenshot({ path: info.outputPath("pointer.png") });
});

test("a card follows its pull request until it is merged, and can be dismissed", async ({ page }, info) => {
  const ended = { state: "finished" as const, ended_at_ms: start + 60_000, result: "Opened it.", closed_at_ms: null };
  await open(page, asked, [job({ ...ended, pull })]);
  const card = page.getByRole("article");
  await expect(card.locator(".job-pull")).toContainText("Checks running, 3 of 5 done");
  await emit(page, { type: "job", job: job({ ...ended, pull: { ...pull, status: "failing", running: 0, failing: ["macOS"] } }) });
  await expect(card.locator(".job-pull")).toContainText("Check failed: macOS");
  await page.screenshot({ path: info.outputPath("failed-check.png") });
  await emit(page, { type: "job", job: job({ ...ended, pull: { ...pull, status: "ready", passed: 5, running: 0 } }) });
  await expect(card.locator(".job-pull")).toContainText("Checks passed, ready to merge");

  let calls = 0;
  await page.route("**/jobs/job-1/dismiss", (route) => ++calls === 1
    ? route.fulfill({ status: 503, json: { error: "x", message: "Try again." } }) : route.fulfill({ json: { job: job(ended) } }));
  await card.getByRole("button", { name: "Dismiss" }).click();
  await expect(card.getByRole("alert")).toHaveText("Try again.");
  await card.getByRole("button", { name: "Dismiss" }).click();
  await expect(card.getByRole("alert")).toHaveCount(0);
  expect(calls).toBe(2);
  await emit(page, { type: "job", job: job({ ...ended, closed_at_ms: Date.now(), pull: { ...pull, state: "MERGED", status: "merged" } }) });
  await expect(card.locator(".job-pull")).toContainText("Merged");
  await expect(card.getByRole("button", { name: "Dismiss" })).toHaveCount(0);
});

test("open work stays within reach at the bottom once its card is out of sight", async ({ page }, info) => {
  const messages = [...asked, message("ask-2", "user", "Meanwhile, what is an LSM tree?"), long];
  const jobs = [
    job({ state: "finished", ended_at_ms: start + 60_000, closed_at_ms: null, pull }),
    job({ id: "job-2", title: "Handle curly quotes", doing: "Running the checks", closed_at_ms: null }),
    job({ id: "job-3", title: "Name the release", state: "finished", ended_at_ms: start + 1, closed_at_ms: null, result: "Named it." }),
    job({ id: "job-4", title: "Over and done with", state: "finished", ended_at_ms: start + 1, closed_at_ms: start + 1 }),
  ];
  await open(page, messages, jobs);
  const strip = page.getByRole("group", { name: "Open jobs" });
  await expect(strip.getByRole("button")).toHaveCount(3);
  await expect(strip.getByRole("button").first()).toContainText("Running the checks");
  await expect(strip).toContainText("PR 7: Checks running, 3 of 5 done");
  await expect(strip).not.toContainText("Over and done with");
  // The strip takes its room without hiding the end of the chat from a reader who is at it.
  await expect.poll(() => page.locator(".thread").evaluate((el) => el.scrollHeight - el.scrollTop - el.clientHeight)).toBeLessThan(2);
  await page.screenshot({ path: info.outputPath("strip.png") });
  await strip.getByRole("button", { name: "1 more" }).click();
  await expect(strip).toContainText("Named it.");
  await strip.getByRole("button", { name: /Handle curly quotes/ }).click();
  await expect(page.locator("#job-job-2")).toBeInViewport();
  await expect(strip.getByRole("button", { name: /Handle curly quotes/ })).toHaveCount(0);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= document.documentElement.clientWidth)).toBe(true);
});
