import { test, expect, existingChat } from "./fixtures";

test("read and image activity opens the files it identifies", async ({ page }) => {
  await page.route(`**/api/chats/${existingChat.id}`, async route => {
    if (route.request().method() !== "GET") return route.fallback();
    await route.fulfill({ json: { chat: existingChat, previews: {}, messages: [{
      id: "reply", chat_id: existingChat.id, role: "assistant", text: "Read both files.",
      status: "complete", reason: null, created_at_ms: existingChat.created_at_ms,
      sources: [], images: [], attachments: [], activity: [
        { call_id: "multiple", tool: "read_file", target: null, targets: ["alpha.txt", "beta.txt"], state: "done", operation: null, error: null },
        { call_id: "one", tool: "read_file", target: "gamma.txt", state: "done", operation: null, error: null },
        { call_id: "pdf", tool: "read_pdf", target: "report.pdf", state: "done", operation: null, error: null },
        { call_id: "image", tool: "view_image", target: "photo.png", state: "done", operation: null, error: null },
      ],
    }] } });
  });
  await page.route(`**/api/chats/${existingChat.id}/files`, route => route.fulfill({ json: {
    files: ["alpha.txt", "beta.txt", "gamma.txt", "photo.png", "report.pdf"].map(path => ({ path, size: 4, modified_at_ms: 1 })), more: false,
  } }));
  await page.route(`**/api/chats/${existingChat.id}/files/*.txt*`, route => route.fulfill({ body: `contents of ${new URL(route.request().url()).pathname.split("/").pop()}` }));
  await page.route(`**/api/chats/${existingChat.id}/files/photo.png*`, route => route.fulfill({ contentType: "image/png", body: "" }));
  await page.goto(`/c/${existingChat.id}`);
  await page.getByRole("button", { name: "4 actions", exact: true }).click();
  const panel = page.getByRole("complementary", { name: "Files" });
  for (const name of ["alpha.txt", "beta.txt"]) {
    await page.getByRole("button", { name, exact: true }).click();
    await expect(panel).toContainText(`contents of ${name}`);
    await panel.getByRole("button", { name: "Close files" }).click();
  }
  await page.getByRole("button", { name: "Read gamma.txt", exact: true }).click();
  await expect(panel).toContainText("contents of gamma.txt");
  await panel.getByRole("button", { name: "Close files" }).click();
  await page.getByRole("button", { name: "Read report.pdf", exact: true }).click();
  await expect(panel).toContainText("PDF document.");
  await panel.getByRole("button", { name: "Close files" }).click();
  await page.getByRole("button", { name: "Looked at photo.png", exact: true }).click();
  await expect(panel).toContainText("photo.png");
});
