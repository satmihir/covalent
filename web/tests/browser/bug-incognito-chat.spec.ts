import type { Page } from "@playwright/test";
import { test, expect, existingChat } from "./fixtures";

const secret = { ...existingChat, id: "abcdefabcdef0001", title: null, workspace: null, incognito: true };

/** Serve an incognito chat: creating it, its thread, sends and ending it. */
async function serveIncognito(page: Page, { sendStatus = 200 }: { sendStatus?: number } = {}) {
  const seen = { created: [] as unknown[], ended: [] as string[], sent: [] as string[] };
  await page.route("**/api/chats", (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: { chats: [existingChat], fork_available: true } });
    if (route.request().method() !== "POST") return route.fallback();
    seen.created.push(route.request().postDataJSON());
    return route.fulfill({ json: { chat: secret } });
  });
  await page.route(`**/api/chats/${secret.id}`, (route) => {
    if (route.request().method() === "DELETE") {
      seen.ended.push(secret.id);
      return route.fulfill({ json: {} });
    }
    return route.fulfill({ json: { chat: secret, messages: [], previews: {}, jobs: [] } });
  });
  await page.route(`**/api/chats/${secret.id}/messages`, async (route) => {
    const body = route.request().postDataJSON();
    seen.sent.push(body.text);
    if (sendStatus !== 200) {
      return route.fulfill({ status: sendStatus, json: { error: "incognito_ended", message: "This incognito chat has ended." } });
    }
    const common = { chat_id: secret.id, status: "complete", reason: null, created_at_ms: Date.now(), sources: [], images: [], activity: [], attachments: [] };
    await route.fulfill({ json: { messages: [
      { ...common, id: body.request_id, role: "user", text: body.text },
      { ...common, id: "incognito-reply", role: "assistant", text: "Kept only in memory." },
    ] } });
  });
  return seen;
}

test("an incognito chat is marked, never listed or addressed by ID, and ends when asked", async ({ page }) => {
  const seen = await serveIncognito(page);
  await page.goto("/");
  const storage = await page.evaluate(() => JSON.stringify(localStorage));
  await page.getByRole("button", { name: "New incognito chat" }).click();
  await expect(page).toHaveURL("/incognito");
  await expect(page.getByRole("heading", { name: "Incognito chat" })).toBeVisible();
  await expect(page.locator(".topbar").getByText("Incognito", { exact: true })).toBeVisible();
  // Nothing that would reach files, servers or a saved setting is offered.
  await expect(page.locator('input[type="file"]')).toHaveCount(0);

  const composer = page.getByRole("textbox", { name: "Message", exact: true });
  await composer.fill("A secret plan");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.getByText("Kept only in memory.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Fork from here" })).toHaveCount(0);
  expect(seen.created).toEqual([{ model: null, effort: null, incognito: true }]);
  await expect(page).toHaveURL("/incognito");
  await expect(page.getByRole("note").filter({ hasText: "Incognito: not saved, no memory." })).toBeVisible();
  await expect(page.locator(".chat-list")).not.toContainText("A secret plan");
  await expect(page.locator(`a[href="/c/${secret.id}"]`)).toHaveCount(0);
  expect(await page.evaluate(() => JSON.stringify(localStorage))).toBe(storage);

  await page.getByRole("button", { name: "End incognito" }).click();
  await expect.poll(() => seen.ended).toEqual([secret.id]);
  await expect(page).toHaveURL("/");
  await expect(page.getByText("Incognito chat ended. Nothing of it was saved.")).toBeVisible();
  await expect(page.getByText("A secret plan")).toHaveCount(0);
  expect(page.url()).not.toContain(secret.id);
});

test("leaving an incognito chat for another chat ends it", async ({ page }) => {
  const seen = await serveIncognito(page);
  await page.goto("/incognito");
  await expect(page.getByRole("heading", { name: "Incognito chat" })).toBeVisible();
  await page.getByRole("textbox", { name: "Message", exact: true }).fill("Something private");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.getByText("Kept only in memory.")).toBeVisible();
  await page.getByRole("link", { name: existingChat.title! }).click();
  await expect(page).toHaveURL(`/c/${existingChat.id}`);
  await expect.poll(() => seen.ended).toEqual([secret.id]);
  await expect(page.getByText("Something private")).toHaveCount(0);
});

test("a chat the server has ended starts a fresh incognito view and says so", async ({ page }) => {
  const seen = await serveIncognito(page, { sendStatus: 410 });
  await page.goto("/incognito");
  await page.getByRole("textbox", { name: "Message", exact: true }).fill("Are you still there?");
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.getByText("This incognito chat has ended. Nothing of it was saved.")).toBeVisible();
  await expect(page).toHaveURL("/incognito");
  await expect(page.getByRole("heading", { name: "Incognito chat" })).toBeVisible();
  await expect(page.getByText("Are you still there?")).toHaveCount(0);
  expect(seen.sent).toEqual(["Are you still there?"]);
});
