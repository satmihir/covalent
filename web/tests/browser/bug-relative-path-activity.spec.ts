import { test, expect, existingChat } from "./fixtures";

test("file activity resolves safe relative spellings to the listed file", async ({ page }) => {
  await page.route(`**/api/chats/${existingChat.id}`, async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const action = (id: string, target: string) => ({
      call_id: id, tool: "write_file", target, state: "done", operation: "create", error: null,
    });
    await route.fulfill({ json: { chat: existingChat, previews: {}, messages: [{
      id: "reply", chat_id: existingChat.id, role: "assistant", text: "Created the file.",
      status: "complete", reason: null, created_at_ms: existingChat.created_at_ms,
      sources: [], images: [], attachments: [], activity: [
        action("one", "./example.txt"), action("two", "tmp//../example.txt"),
        action("three", "../example.txt"),
      ],
    }] } });
  });
  await page.goto(`/c/${existingChat.id}`);
  const panel = page.getByRole("complementary", { name: "Files" });
  await page.getByRole("button", { name: "Files", exact: true }).click();
  const listed = panel.getByRole("button", { name: /example\.txt/ });
  await expect(listed.locator('[title="Changed by the latest reply"]')).toBeVisible();
  await panel.getByRole("button", { name: "Close files" }).click();
  await page.getByRole("button", { name: "3 actions" }).click();
  for (const target of ["./example.txt", "tmp//../example.txt"]) {
    await page.getByRole("button", { name: `Created ${target}`, exact: true }).click();
    await expect(panel).toContainText("Browser fixture file.");
    await expect(panel.getByRole("link", { name: "Download", exact: true })).toBeVisible();
    await panel.getByRole("button", { name: "Close files" }).click();
  }
  // An activity path escaping the folder must never open a same-named local file.
  await page.getByRole("button", { name: "Created ../example.txt", exact: true }).click();
  await expect(panel).toContainText("This file is no longer in the folder.");
  await expect(panel.getByRole("link", { name: "Download", exact: true })).toHaveCount(0);
});
