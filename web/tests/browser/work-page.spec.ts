import { expect, test, existingChat } from "./fixtures";
import type { Job } from "../../src/api";

const question = (id: string, at: number) => ({ id, text: `Choose ${id}?`, options: [{ label: "Yes", cost: null }, { label: "No", cost: null }], state: "open" as const, answer: null, asked_at_ms: at, answered_at_ms: null });
const job = (id: string, at: number): Job => ({ id, chat_id: existingChat.id, title: `Job ${id}`, state: "waiting", question: question(id, at), message_id: null, session_id: "s", backend: "re:agent", name: id, repo: "", doing: null, done: null, total: null, action: null, result: null, evidence: null, note: null, git: null, notice_id: null, has_reply: false, started_at_ms: 0, ended_at_ms: null });

test("questions stay in place and keep a draft when another job updates", async ({ page }) => {
  const first = job("first", 1), second = job("second", 2);
  await page.route("**/api/jobs", route => route.fulfill({ json: { jobs: [second, first] } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
  await page.addInitScript(() => {
    class Stream {
      onopen: (() => void) | null = null;
      onmessage: ((event: MessageEvent) => void) | null = null;
      constructor() { (window as unknown as { emit: (s: string) => void }).emit = s => this.onmessage?.(new MessageEvent("message", { data: s })); setTimeout(() => this.onopen?.()); }
      close() {}
    }
    window.EventSource = Stream as unknown as typeof EventSource;
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/work");
  await expect(page.getByRole("heading", { name: "Two things need you" })).toBeVisible();
  const cards = page.locator(".work-question-card");
  await expect(cards.first()).toContainText("Job first");
  await cards.first().getByRole("button", { name: "Something else" }).click();
  await cards.first().getByLabel("Your answer").fill("My draft");
  await page.evaluate(data => (window as unknown as { emit: (s: string) => void }).emit(data), JSON.stringify({ type: "job", job: { ...second, doing: "New update" } }));
  await expect(cards.first().getByLabel("Your answer")).toHaveValue("My draft");
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});


test("a new request keeps its chat, text and request ID after a failed send", async ({ page }) => {
  await page.addInitScript(() => { localStorage.setItem("covalent.model", "test-model"); localStorage.setItem("covalent.effort", "high"); });
  await page.route("**/api/jobs", route => route.fulfill({ json: { jobs: [] } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
  await page.route("**/api/models", route => route.fulfill({ json: { models: [{ id: "test-model", efforts: ["low", "high"], effort: "low" }], default: null, default_effort: null } }));
  const created: unknown[] = [], sent: { request_id: string; text: string }[] = [];
  await page.route("**/api/chats", route => {
    if (route.request().method() !== "POST") return route.fallback();
    created.push(route.request().postDataJSON());
    return route.fulfill({ json: { chat: existingChat } });
  });
  await page.route(`**/api/chats/${existingChat.id}/messages`, route => {
    sent.push(route.request().postDataJSON());
    return sent.length === 1 ? route.fulfill({ status: 503, json: { error: "offline", message: "Try again." } }) : route.fulfill({ json: { messages: [] } });
  });
  await page.goto("/work");
  await expect(page.getByRole("link", { name: "Covalent home" })).toHaveAttribute("href", "/");
  const field = page.getByRole("textbox", { name: "What else needs doing?" });
  await field.fill("Fix the build");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("Try again.");
  await expect(field).toHaveValue("Fix the build");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page).toHaveURL(`/c/${existingChat.id}`);
  expect(created).toEqual([{ model: "test-model", effort: "high" }]);
  expect(sent).toHaveLength(2);
  expect(sent[0].text).toBe("Fix the build");
  expect(sent[1].request_id).toBe(sent[0].request_id);
  expect(sent[1].text).toBe(sent[0].text);
});


test("long job text and failed work remain readable on a phone", async ({ page }) => {
  const long = "long".repeat(80);
  const failed = { ...job("failed", 0), title: long, state: "failed" as const, question: null, ended_at_ms: Date.now(), note: long };
  const waiting = { ...job("waiting", 1), title: long, question: { ...question("long", 1), text: long } };
  await page.route("**/api/jobs", route => route.fulfill({ json: { jobs: [failed, waiting] } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/work");
  await expect(page.getByRole("region", { name: "Done" })).toContainText("Failed");
  await expect(page.getByRole("group", { name: long })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  await expect(page.getByRole("textbox", { name: "What else needs doing?" })).toBeVisible();
});

test("when work cannot load the page still offers a retry and a way to start", async ({ page }) => {
  await page.route("**/api/jobs", route => route.fulfill({ status: 503, json: { error: "offline", message: "The server is unavailable." } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
  await page.goto("/work");
  await expect(page.getByRole("alert").first()).toContainText("The server is unavailable.");
  await expect(page.getByRole("button", { name: "Retry" }).first()).toBeVisible();
  await expect(page.getByRole("textbox", { name: "What else needs doing?" })).toBeVisible();
});


test("editing a failed request keeps its new chat but uses a new request ID without reloading", async ({ page }) => {
  await page.route("**/api/jobs", route => route.fulfill({ json: { jobs: [] } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
  let creates = 0;
  const messages: { request_id: string; text: string }[] = [];
  await page.route("**/api/chats", route => {
    if (route.request().method() !== "POST") return route.fallback();
    creates++;
    return route.fulfill({ json: { chat: existingChat } });
  });
  await page.route(`**/api/chats/${existingChat.id}/messages`, route => {
    messages.push(route.request().postDataJSON());
    return messages.length === 1 ? route.fulfill({ status: 503, json: { message: "Try again." } }) : route.fulfill({ json: { messages: [] } });
  });
  await page.goto("/work");
  await page.evaluate(() => { (window as unknown as { sentinel: number }).sentinel = 53; });
  const field = page.getByRole("textbox", { name: "What else needs doing?" });
  await field.fill("First request");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("Try again.");
  await field.fill("Changed request");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page).toHaveURL(`/c/${existingChat.id}`);
  expect(creates).toBe(1);
  expect(messages.map(message => message.text)).toEqual(["First request", "Changed request"]);
  expect(messages[1].request_id).not.toBe(messages[0].request_id);
  expect(await page.evaluate(() => (window as unknown as { sentinel: number }).sentinel)).toBe(53);
  await page.goBack();
  await expect(page.getByRole("textbox", { name: "What else needs doing?" })).toHaveValue("");
});

test("the work composer stays at the bottom without hiding content", async ({ page }) => {
  const jobs = Array.from({ length: 8 }, (_, n) => job(`j${n}`, n));
  await page.route("**/api/jobs", route => route.fulfill({ json: { jobs } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/work");
  const field = page.getByRole("textbox", { name: "What else needs doing?" });
  await expect(field).toBeInViewport();
  await page.locator(".work-scroll").evaluate(el => { el.scrollTop = el.scrollHeight; });
  await expect(field).toBeInViewport();
  const space = await page.evaluate(() => {
    const reach = document.querySelector(".work-reach")!.getBoundingClientRect();
    const dock = document.querySelector(".work-compose-dock")!.getBoundingClientRect();
    return dock.top - reach.bottom;
  });
  expect(space).toBeGreaterThanOrEqual(0);
});


test("returning from a job keeps the Work overview's scroll position", async ({ page }) => {
  const jobs = Array.from({ length: 15 }, (_, n) => job(`j${n}`, n));
  await page.route("**/api/jobs", route => route.fulfill({ json: { jobs } }));
  await page.route("**/api/jobs/j0", route => route.fulfill({ json: { job: jobs[0], chat_title: "Chat", history: [] } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/work");
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  const scroller = page.locator(".work-scroll");
  await scroller.evaluate(el => { el.scrollTop = 500; });
  await expect.poll(() => scroller.evaluate(el => el.scrollTop)).toBe(500);
  await page.evaluate(() => { (document.querySelector('.work-card-header a') as HTMLAnchorElement).click(); });
  await expect(page).toHaveURL(/\/j\/j\d+$/);
  await page.getByRole("link", { name: "All work" }).click();
  await expect.poll(() => page.locator(".work-scroll").evaluate(el => el.scrollTop)).toBe(500);
});


test("wide headings have room above and question titles keep their full accessible text", async ({ page }) => {
  const title = "A very long job title that describes the work ".repeat(12);
  const waiting = { ...job("waiting", 1), title };
  const running = { ...job("running", 2), state: "working" as const, question: null };
  await page.route("**/api/jobs", route => route.fulfill({ json: { jobs: [waiting, running] } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/work");
  const heading = page.getByRole("heading", { name: "One thing needs you" });
  const runningHeading = page.getByRole("heading", { name: "Running now" });
  await expect(heading).toBeVisible();
  const header = await page.locator(".work-header").boundingBox();
  const left = await heading.boundingBox();
  const right = await runningHeading.boundingBox();
  expect(left!.y - (header!.y + header!.height)).toBeGreaterThanOrEqual(30);
  expect(Math.abs(left!.y - right!.y)).toBeLessThan(2);
  const cardTitle = page.locator(".work-card-title");
  await expect(cardTitle).toHaveText(title);
  await expect(cardTitle).toHaveAttribute("title", title);
  const dimensions = await cardTitle.evaluate(el => ({ height: el.getBoundingClientRect().height, line: parseFloat(getComputedStyle(el).lineHeight), scroll: el.scrollHeight }));
  expect(dimensions.height).toBeLessThanOrEqual(dimensions.line * 2 + 1);
  expect(dimensions.scroll).toBeGreaterThan(dimensions.height);
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(cardTitle).toHaveAttribute("title", title);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});


test("empty work keeps the chat link together on a phone", async ({ page }) => {
  await page.route("**/api/jobs", route => route.fulfill({ json: { jobs: [] } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/work");
  const link = page.getByRole("link", { name: "Go to chat" });
  await expect(link).toBeVisible();
  expect(await link.evaluate(el => el.getClientRects().length)).toBe(1);
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});


test("changing estimates do not move running work and its neighbors on a phone", async ({ page }) => {
  const running = { ...job("running", 1), title: "A longer running job", state: "working" as const, question: null, doing: "Reading files", left: null };
  await page.route("**/api/jobs", route => route.fulfill({ json: { jobs: [running] } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
  await page.addInitScript(() => {
    class Stream {
      onopen: (() => void) | null = null;
      onmessage: ((event: MessageEvent) => void) | null = null;
      constructor() { (window as unknown as { emit: (s: string) => void }).emit = s => this.onmessage?.(new MessageEvent("message", { data: s })); setTimeout(() => this.onopen?.()); }
      close() {}
    }
    window.EventSource = Stream as unknown as typeof EventSource;
  });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/work");
  const row = page.getByRole("region", { name: "Running now" }).locator(".work-row");
  await expect(row).toContainText("Too early to guess");
  const bounds = async () => page.evaluate(() => ["#work-running", ".work-row", ".work-detail", "#work-done"].map(selector => {
    const r = document.querySelector(selector)!.getBoundingClientRect(); return [r.x, r.y, r.width, r.height];
  }));
  let first: number[][] | null = null;
  for (const [low, high, slipped, words, summary] of [[120000, 240000, false, "About 2 to 4 min left", "A longer running job has about 2 to 4 minutes to go."], [10000, 45000, false, "Under a minute left", "A longer running job has under a minute to go."], [10000, 45000, true, "Taking longer than expected", "A longer running job is taking longer than expected."]] as const) {
    await page.evaluate(data => (window as unknown as { emit: (s: string) => void }).emit(data), JSON.stringify({ type: "job", job: { ...running, left: { low_ms: low, high_ms: high, at_ms: Date.now(), slipped } } }));
    await expect(row).toContainText(words);
    await expect(page.locator('.work-intro[dir="auto"]')).toHaveText(summary);
    if (first === null) first = await bounds();
    else expect(await bounds()).toEqual(first);
  }
  await page.evaluate(data => (window as unknown as { emit: (s: string) => void }).emit(data), JSON.stringify({ type: "job", job: { ...running, doing: "Reading and checking the migration for compatibility with existing work and every supported configuration" } }));
  await expect(row).toContainText("every supported configuration");
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
});
