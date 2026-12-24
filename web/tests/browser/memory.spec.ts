import type { Fact, Message } from "../../src/api";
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
