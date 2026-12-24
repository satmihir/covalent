import { expect, existingChat, test } from "./fixtures";

const question = { id: "q", text: "Choose?", state: "open", options: [], answer: null, asked_at_ms: 1, answered_at_ms: null };
const job = { id: "00000000000000a1", chat_id: existingChat.id, chat_title: existingChat.title, title: "A job", state: "working", question,
  message_id: null, session_id: "s", backend: "re:agent", name: "s", repo: "r", doing: null, done: null, total: null,
  action: null, result: null, evidence: null, note: null, git: null, notice_id: null, has_reply: false, started_at_ms: 1, ended_at_ms: null };

test.beforeEach(async ({ page }) => {
  await page.route("**/api/jobs", route => route.fulfill({ json: { jobs: [job, { ...job, id: "00000000000000a2", chat_id: "other" }] } }));
  await page.route("**/api/jobs/00000000000000a1", route => route.fulfill({ json: { job, chat_title: existingChat.title, history: [] } }));
  await page.route("**/api/push", route => route.fulfill({ json: { key: "", prefs: { question: true, ended: true, late: true } } }));
});

test("work and browser history keep the chat document, draft, file and selected chat", async ({ page }) => {
  await page.goto(`/c/${existingChat.id}`);
  await page.evaluate(() => { (window as unknown as { sentinel: number }).sentinel = 47; });
  await page.getByRole("textbox", { name: "Message" }).fill("A draft kept across pages");
  await page.locator('.composer input[type="file"]').setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("notes") });
  await expect(page.getByRole("link", { name: /^Work/ })).toHaveText(/Work\s*2/);
  await page.getByRole("link", { name: /^Work/ }).click();
  await expect(page).toHaveURL(/\/work$/);
  await expect(page.getByRole("main")).toHaveCount(1);
  await expect(page).toHaveTitle(/Work/);
  await expect(page.getByRole("main")).toBeFocused();
  await page.getByRole("link", { name: "Chat", exact: true }).click();
  await expect(page).toHaveURL(new RegExp(`/c/${existingChat.id}$`));
  await expect(page.getByRole("textbox", { name: "Message" })).toHaveValue("A draft kept across pages");
  await expect(page.getByRole("button", { name: "Remove notes.txt" })).toBeVisible();
  expect(await page.evaluate(() => (window as unknown as { sentinel: number }).sentinel)).toBe(47);
  await page.goBack();
  await expect(page).toHaveURL(/\/work$/);
  await page.goBack();
  await expect(page).toHaveURL(new RegExp(`/c/${existingChat.id}$`));
  await expect(page.getByRole("textbox", { name: "Message" })).toHaveValue("A draft kept across pages");
});

test("job route is client-side and phone header remains usable", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/c/${existingChat.id}`);
  await expect(page.getByRole("button", { name: "Open sidebar" })).toBeVisible();
  await expect(page.getByRole("link", { name: /^Work/ })).toBeVisible();
  expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
  await page.evaluate(() => {
    (window as unknown as { sentinel: number }).sentinel = 23;
    const a = document.createElement("a"); a.href = "/j/00000000000000a1"; a.textContent = "Test job"; document.body.append(a);
  });
  await page.getByRole("link", { name: "Test job" }).click();
  await expect(page.getByRole("heading", { name: "A job" })).toBeVisible();
  await expect(page.getByRole("main")).toHaveCount(1);
  expect(await page.evaluate(() => (window as unknown as { sentinel: number }).sentinel)).toBe(23);
  await page.goBack();
  await expect(page.getByRole("textbox", { name: "Message" })).toBeVisible();
});


test.describe("inside the native app", () => {
  test.use({ nativeBridge: true });
  test("its phone header and navigation stay usable", async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto(`/c/${existingChat.id}`);
    await expect(page.getByRole("button", { name: "Open sidebar" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Files", exact: true })).toBeVisible();
    await expect(page.getByRole("link", { name: /^Work/ })).toBeVisible();
    expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBe(0);
    await page.getByRole("link", { name: /^Work/ }).click();
    await expect(page).toHaveURL(/\/work$/);
  });
});

test("leaving a chat closes a dialog even when navigation comes from history", async ({ page }) => {
  await page.goto(`/c/${existingChat.id}`);
  await page.getByRole("button", { name: "Personalization" }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.evaluate(() => { history.pushState(null, "", "/work"); dispatchEvent(new PopStateEvent("popstate")); });
  await expect(page.getByRole("main")).toBeFocused();
  await expect(page.locator(".app dialog[open]")).toHaveCount(0);
  await page.goBack();
  await expect(page.getByRole("textbox", { name: "Message" })).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});


test("returning to chat keeps the reader's place in a long thread", async ({ page }) => {
  const messages = Array.from({ length: 40 }, (_, n) => ({ id: `m${n}`, chat_id: existingChat.id, role: "assistant", text: `Reply ${n}: ${"A long explanation. ".repeat(30)}`, status: "complete", reason: null, created_at_ms: n, sources: [], images: [], activity: [], attachments: [] }));
  await page.route(`**/api/chats/${existingChat.id}`, route => route.fulfill({ json: { chat: existingChat, messages, previews: {} } }));
  await page.goto(`/c/${existingChat.id}`);
  await expect(page.getByText(/Reply 39:/)).toBeAttached();
  const thread = page.locator(".thread");
  await thread.evaluate(el => { el.scrollTop = 500; });
  await expect.poll(() => thread.evaluate(el => el.scrollTop)).toBe(500);
  await page.getByRole("link", { name: /^Work/ }).click();
  await page.getByRole("link", { name: "Chat", exact: true }).click();
  await expect.poll(() => thread.evaluate(el => el.scrollTop)).toBe(500);
});


test("a first load on Work mounts chat only when asked", async ({ page }) => {
  await page.goto("/work");
  await expect(page.locator(".app")).toHaveCount(0);
  await page.getByRole("link", { name: "Chat", exact: true }).click();
  await expect(page.getByRole("textbox", { name: "Message" })).toBeVisible();
  await expect(page).toHaveURL(/\/$/);
  await page.getByRole("textbox", { name: "Message" }).fill("First draft");
  await page.goBack();
  await expect(page.locator(".app")).toHaveAttribute("hidden", "");
  await page.goForward();
  await expect(page.getByRole("textbox", { name: "Message" })).toHaveValue("First draft");
});


test("the card, job and Work links keep the chat draft through a complete trip", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const message = { id: "reply-1", chat_id: existingChat.id, role: "assistant", text: "On it.", status: "complete", reason: null, created_at_ms: 1, sources: [], images: [], activity: [], attachments: [] };
  await page.route(`**/api/chats/${existingChat.id}`, route => route.fulfill({ json: { chat: existingChat, messages: [message], jobs: [{ ...job, message_id: "reply-1" }], previews: {} } }));
  await page.goto(`/c/${existingChat.id}`);
  await page.evaluate(() => { (window as unknown as { sentinel: number }).sentinel = 53; });
  await page.getByRole("textbox", { name: "Message" }).fill("Keep this draft");
  await page.getByRole("article", { name: "Job: A job" }).getByRole("link", { name: "See the work" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "A job" })).toBeVisible();
  await page.getByRole("link", { name: "All work" }).click();
  await expect(page.getByRole("heading", { name: "Two things need you" })).toBeVisible();
  await page.getByRole("link", { name: "Chat", exact: true }).click();
  await expect(page.getByRole("textbox", { name: "Message" })).toHaveValue("Keep this draft");
  expect(await page.evaluate(() => (window as unknown as { sentinel: number }).sentinel)).toBe(53);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
});
