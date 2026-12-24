import { test, expect, existingChat } from "./fixtures";

test("retrying a failed reply preserves and can later send the composer's draft and attachment", async ({ page }) => {
  const id = existingChat.id;
  const row = (id: string, role: "user" | "assistant", text: string, status: "complete" | "interrupted", attachments: { path: string; size: number }[] = []) => ({
    id, chat_id: existingChat.id, role, text, status, reason: status === "interrupted" ? "Reply interrupted" : null,
    created_at_ms: existingChat.created_at_ms, sources: [], images: [], activity: [], attachments,
  });
  const history = [row("original", "user", "Earlier prompt", "complete", [{ path: "old.txt", size: 3 }]),
    row("failed", "assistant", "", "interrupted"), row("yes-prompt", "user", "Yes", "complete"),
    row("yes-failed", "assistant", "", "interrupted")];
  const posts: { text: string; attachments: string[] }[] = [];
  let failRetry = true;
  await page.route(`**/api/chats/${id}`, (route) => route.fulfill({ json: { chat: existingChat, messages: history, previews: {} } }));
  await page.route(`**/api/chats/${id}/files/tides.txt`, async (route) => {
    if (route.request().method() !== "PUT") return route.fallback();
    await route.fulfill({ json: { path: "tides.txt", size: 5 } });
  });
  await page.route(`**/api/chats/${id}/messages`, async (route) => {
    const body = route.request().postDataJSON();
    posts.push(body);
    if (failRetry) {
      failRetry = false;
      return route.fulfill({ status: 500, json: { error: "retry_failed", message: "Retry failed" } });
    }
    const messages = [...history, row(body.request_id, "user", body.text, "complete"),
      row(`reply:${body.request_id}`, "assistant", "Done.", "complete")];
    return route.fulfill({ json: { messages } });
  });
  await page.goto(`/c/${id}`);
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  const attachment = page.getByRole("button", { name: "Remove tides.txt" });
  await draft.fill("A long letter I have not sent yet");
  await page.locator('.composer input[type="file"]').setInputFiles({ name: "tides.txt", mimeType: "text/plain", buffer: Buffer.from("tides") });
  const retry = page.getByRole("button", { name: "Retry", exact: true });
  await retry.first().click();
  await expect(page.getByText("Retry failed")).toBeVisible();
  await expect(draft).toHaveValue("A long letter I have not sent yet");
  await expect(attachment).toBeVisible();
  await retry.first().click();
  await expect.poll(() => posts.length).toBe(2);
  await expect(page.getByText("Done.")).toBeVisible();
  await expect(draft).toHaveValue("A long letter I have not sent yet");
  await expect(attachment).toBeVisible();
  expect(posts[0]).toMatchObject({ text: "Earlier prompt", attachments: ["old.txt"] });
  expect(posts[1]).toMatchObject({ text: "Earlier prompt", attachments: ["old.txt"] });
  await page.getByRole("button", { name: "Send message", exact: true }).click();
  await expect.poll(() => posts.length).toBe(3);
  expect(posts[2]).toMatchObject({ text: "A long letter I have not sent yet", attachments: ["tides.txt"] });
  await expect(page.getByRole("button", { name: "Stop reply" })).toHaveCount(0);
  // A short retry that resembles a confirmation must not consume an identical new draft.
  await expect(draft).toHaveValue("");
  await draft.fill("Yes");
  await retry.nth(1).click();
  await expect.poll(() => posts.length).toBe(4);
  await expect(draft).toHaveValue("Yes");
  expect(posts[3]).toMatchObject({ text: "Yes", attachments: [] });
});
