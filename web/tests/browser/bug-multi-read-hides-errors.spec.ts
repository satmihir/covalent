import { test, expect, existingChat } from "./fixtures";

test("partial reads show failed paths and still open successful files", async ({ page }) => {
  await page.route(`**/api/chats/${existingChat.id}`, async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    await route.fulfill({ json: { chat: existingChat, previews: {}, messages: [{
      id: "reply", chat_id: existingChat.id, role: "assistant", text: "One file was missing.",
      status: "complete", reason: null, created_at_ms: existingChat.created_at_ms,
      sources: [], images: [], attachments: [], activity: [{
        call_id: "read", tool: "read_file", target: null, targets: ["notes.txt"],
        state: "failed", operation: null, error: "Could not read: missing.txt",
      }],
    }] } });
  });
  await page.route(`**/api/chats/${existingChat.id}/files`, (route) => route.fulfill({ json: {
    files: [{ path: "notes.txt", size: 6, modified_at_ms: 1 }], more: false,
  } }));
  await page.route(`**/api/chats/${existingChat.id}/files/notes.txt*`, (route) => route.fulfill({ body: "notes!" }));
  await page.goto(`/c/${existingChat.id}`);
  await page.getByRole("button", { name: "Read some files; others failed" }).click();
  const row = page.locator("li.action.failed");
  await expect(row).toContainText("Could not read: missing.txt");
  await expect(row).toContainText("read:");
  await expect(row).not.toContainText("changed before failure");
  await row.getByRole("button", { name: "notes.txt" }).click();
  await expect(page.getByRole("complementary", { name: "Files" })).toContainText("notes!");
});
