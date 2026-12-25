import type { Fact, Message, Noted, Said } from "../../src/api";
import { test, expect, existingChat } from "./fixtures";

const oslo: Fact = { id: "m1", text: "Lives in Oslo.", at_ms: 1_800_000_000_000 };
const cat: Fact = { id: "m2", text: "Has a cat named Miso.", at_ms: 1_800_100_000_000 };

/** Serve keeps facts for a page the way the server does. */
async function serve(page: import("@playwright/test").Page, start: Fact[]) {
  let facts = start;
  await page.route("**/api/memory**", (route) => route.fulfill({ json: { facts } }));
  await page.route("**/api/memory/*", async (route) => {
    const id = new URL(route.request().url()).pathname.split("/")[3];
    if (route.request().method() === "DELETE") facts = facts.filter((fact) => fact.id !== id);
    else {
      const { text } = route.request().postDataJSON();
      if (text.length > 400) {
        return route.fulfill({ status: 400, json: { error: "invalid_argument", message: "the fact is too long" } });
      }
      facts = facts.map((fact) => (fact.id === id ? { ...fact, text } : fact));
    }
    await route.fulfill({ json: {} });
  });
  await page.route("**/api/memory/*/undo", async (route) => {
    const id = new URL(route.request().url()).pathname.split("/")[3];
    facts = facts.filter((fact) => fact.id !== id);
    await route.fulfill({ json: {} });
  });
}

test("the Memory screen edits and deletes what chats saved", async ({ page, isMobile }, testInfo) => {
  await serve(page, [oslo, cat]);
  await page.goto("/");
  if (isMobile) await page.getByRole("button", { name: "Open sidebar" }).click();
  await page.getByRole("button", { name: "Memory", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Memory" });
  // The latest fact comes first.
  await expect(dialog.getByRole("listitem").first()).toContainText(cat.text);
  await page.screenshot({ path: testInfo.outputPath("memory.png") });

  await dialog.getByRole("button", { name: `Edit: ${oslo.text}` }).click();
  await dialog.getByLabel("Fact").fill("x".repeat(401));
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("the fact is too long");
  await dialog.getByLabel("Fact").fill("Lives in Bergen.");
  await dialog.getByRole("button", { name: "Save" }).click();
  await expect(dialog.getByRole("listitem").last()).toContainText("Lives in Bergen.");

  await dialog.getByRole("button", { name: `Delete: ${cat.text}` }).click();
  await expect(dialog.getByRole("listitem")).toHaveCount(1);
  await dialog.getByRole("button", { name: "Delete: Lives in Bergen." }).click();
  await expect(dialog.getByText("Nothing is saved yet.")).toBeVisible();
  await dialog.getByRole("button", { name: "Close" }).click();
  await expect(dialog).not.toBeVisible();
});

test("a reply shows what it saved, and Undo takes it back", async ({ page }, testInfo) => {
  await serve(page, [oslo, cat]);
  const saved = (fact: Fact) => ({
    call_id: fact.id, tool: "remember", target: fact.text, state: "done" as const, operation: null, error: null, memory: fact.id,
  });
  const reply = (id: string, activity: Message["activity"]): Message => ({
    id, chat_id: existingChat.id, role: "assistant", text: "Noted.", status: "complete", reason: null,
    created_at_ms: existingChat.created_at_ms, sources: [], images: [], activity, attachments: [],
  });
  const listed = { call_id: "c1", tool: "list_files", target: ".", state: "done" as const, operation: null, error: null };
  const messages = [reply("1", [saved(oslo)]), reply("2", [listed, saved(cat)])];
  await page.route(`**/api/chats/${existingChat.id}`, (route) =>
    route.fulfill({ json: { chat: existingChat, messages, previews: {} } }));
  await page.goto(`/c/${existingChat.id}`);

  // Both are in sight without unfolding a reply's activity.
  await expect(page.getByText(`Saved to memory: ${oslo.text}`)).toBeVisible();
  await expect(page.getByText(`Saved to memory: ${cat.text}`)).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("undo.png") });
  await page.getByRole("button", { name: "Undo" }).first().click();
  await expect(page.getByText("No longer in memory")).toHaveCount(1);
  await expect(page.getByRole("button", { name: "Undo" })).toHaveCount(1);
});

test("the Memory screen forgets the messages that were picked", async ({ page, isMobile }, testInfo) => {
  await serve(page, [oslo]);
  const said = (id: string, text: string): Said => ({ id, chat_id: existingChat.id, chat: "Moving", date: "2026-12-01", speaker: "user", text });
  let kept = [said("t1", "I live in Oslo now."), said("t2", "Oslo is cold.")];
  await page.route("**/api/history/search", (route) => {
    expect(route.request().postDataJSON()).toEqual({ query: oslo.text });
    return route.fulfill({ json: { results: kept } });
  });
  await page.route("**/api/history/forget", (route) => {
    const { ids } = route.request().postDataJSON();
    kept = kept.filter((message) => !ids.includes(message.id));
    return route.fulfill({ json: { forgotten: ids.length } });
  });
  await page.goto("/");
  if (isMobile) await page.getByRole("button", { name: "Open sidebar" }).click();
  await page.getByRole("button", { name: "Memory", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Memory" });
  // Deleting a fact offers to look for where it was said, and forgets nothing by itself.
  await dialog.getByRole("button", { name: `Delete: ${oslo.text}` }).click();
  await expect(dialog.getByText("Chats can still find where you said it")).toBeVisible();
  await expect(dialog.getByLabel("Search earlier chats")).toHaveValue(oslo.text);
  await dialog.getByRole("button", { name: "Search" }).click();
  await expect(dialog.getByRole("button", { name: "Forget", exact: true })).toBeDisabled();
  await dialog.getByLabel("I live in Oslo now.").check();
  await page.screenshot({ path: testInfo.outputPath("forget.png") });
  await dialog.getByRole("button", { name: "Forget 1 for good" }).click();
  await expect(dialog.getByText("1 message was forgotten.")).toBeVisible();
  await expect(dialog.getByText("I live in Oslo now.")).toHaveCount(0);
  expect(kept.map((message) => message.id)).toEqual(["t2"]);
  await dialog.getByRole("button", { name: "Moving" }).click();
  await expect(page).toHaveURL(`/c/${existingChat.id}`);
});

test("notes are listed by topic, and are taken out as wrong or with their messages", async ({ page, isMobile }, testInfo) => {
  const said = (id: string, text: string): Said => ({ id, chat_id: existingChat.id, chat: "Weekend", date: "2026-12-01", speaker: "user", text });
  let notes: Noted[] = [
    { id: "n3", topic: "Music", text: "Listens to Opeth.", date: "2026-12-03", said: [said("t3", "Opeth all day")] },
    { id: "n2", topic: "Garden", text: "Grows tomatoes.", date: "2026-12-02", said: [said("t2", "My tomatoes have blight")] },
    { id: "n1", topic: "Music", text: "Has seen Mastodon live.", date: "2026-12-01", said: [said("t0", "Mastodon!"), said("t1", "What a concert")] },
  ];
  let forgotten: string[] = [];
  await page.route("**/api/notes", (route) => route.fulfill({ json: { notes } }));
  await page.route("**/api/notes/*", (route) => {
    notes = notes.filter((note) => !route.request().url().endsWith(note.id));
    return route.fulfill({ json: {} });
  });
  await page.route("**/api/history/forget", (route) => {
    forgotten = route.request().postDataJSON().ids;
    notes = notes.filter((note) => !note.said.some((message) => forgotten.includes(message.id)));
    return route.fulfill({ json: { forgotten: forgotten.length } });
  });
  await page.goto("/");
  if (isMobile) await page.getByRole("button", { name: "Open sidebar" }).click();
  await page.getByRole("button", { name: "Memory", exact: true }).click();
  const section = page.getByRole("region", { name: "Notes" });
  await expect(section.locator("summary")).toHaveText(["Music 2", "Garden 1"]);
  await section.getByText("Music").click();
  await section.getByRole("button", { name: "2 messages" }).click();
  await expect(section.getByText("What a concert")).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("notes.png") });
  await section.getByRole("button", { name: "Forget these 2 messages for good" }).click();
  await expect(section.getByText("Has seen Mastodon live.")).toHaveCount(0);
  expect(forgotten).toEqual(["t0", "t1"]);
  await section.getByRole("button", { name: "Wrong: Listens to Opeth." }).click();
  await expect(section.locator("summary")).toHaveText(["Garden 1"]);
  await section.getByText("Garden").click();
  await section.getByRole("button", { name: "1 message" }).click();
  await section.getByRole("button", { name: "Weekend" }).click();
  await expect(page).toHaveURL(`/c/${existingChat.id}`);
});

test("a chat is deleted only after the user confirms", async ({ page, isMobile }, testInfo) => {
  let deletes = 0;
  await page.route(`**/api/chats/${existingChat.id}`, (route) => {
    if (route.request().method() !== "DELETE") return route.fallback();
    deletes++;
    if (deletes === 1) return route.fulfill({ status: 409, json: { error: "busy", message: "Stop the reply first." } });
    return route.fulfill({ json: {} });
  });
  await page.goto(`/c/${existingChat.id}`);
  if (isMobile) await page.getByRole("button", { name: "Open sidebar" }).click();
  const remove = page.getByRole("button", { name: `Delete ${existingChat.title}` });
  const dialog = page.getByRole("dialog", { name: "Delete chat" });
  await remove.click();
  await page.screenshot({ path: testInfo.outputPath("delete.png") });
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).not.toBeVisible();
  expect(deletes).toBe(0);
  await remove.click();
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(dialog.getByRole("alert")).toHaveText("Stop the reply first.");
  await dialog.getByRole("button", { name: "Delete" }).click();
  await expect(dialog).not.toBeVisible();
  await expect(page).toHaveURL("/");
  await expect(remove).toHaveCount(0);
});
