import { test, expect, existingChat } from "./fixtures";

test("a multi-file edit marks and opens each changed file", async ({ page }) => {
  await page.route(`**/api/chats/${existingChat.id}`, async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    await route.fulfill({ json: { chat: existingChat, previews: {}, messages: [{
      id: "reply", chat_id: existingChat.id, role: "assistant", text: "Updated both files.",
      status: "complete", reason: null, created_at_ms: existingChat.created_at_ms,
      sources: [], images: [], attachments: [], activity: [{
        call_id: "edit", tool: "edit_file", target: null, targets: ["alpha.txt", "beta.txt"],
        state: "done", operation: null, error: null,
      }],
    }] } });
  });
  await page.route(`**/api/chats/${existingChat.id}/files`, route => route.fulfill({ json: {
    files: ["alpha.txt", "beta.txt"].map(path => ({ path, size: 4, modified_at_ms: 1 })), more: false,
  } }));
  await page.route(`**/api/chats/${existingChat.id}/files/*.txt*`, route => route.fulfill({ body: `contents of ${new URL(route.request().url()).pathname.split("/").pop()}` }));
  await page.goto(`/c/${existingChat.id}`);
  const panel = page.getByRole("complementary", { name: "Files" });
  await page.getByRole("button", { name: "Files", exact: true }).click();
  for (const name of ["alpha.txt", "beta.txt"]) {
    await expect(panel.getByRole("button", { name: new RegExp(name) }).locator('[title="Changed by the latest reply"]')).toBeVisible();
  }
  await panel.getByRole("button", { name: "Close files" }).click();
  await page.getByRole("button", { name: "Edited", exact: true }).click();
  for (const name of ["alpha.txt", "beta.txt"]) {
    await page.getByRole("button", { name, exact: true }).click();
    await expect(panel).toContainText(`contents of ${name}`);
    await panel.getByRole("button", { name: "Close files" }).click();
  }
});
