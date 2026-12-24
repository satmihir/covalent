import { test, expect, existingChat } from "./fixtures";

test("copy reports a denied clipboard and falls back when the clipboard API is unavailable", async ({ page }) => {
  const answer = "## Birds\n\n| Bird | Trait |\n| --- | --- |\n| Pelican | Pouch |\n\n```python\nprint('pelican')\n```";
  await page.route(`**/api/chats/${existingChat.id}`, (route) => route.fulfill({ json: {
    chat: existingChat, previews: {}, messages: [{
      id: "reply", chat_id: existingChat.id, role: "assistant", text: answer, status: "complete", reason: null,
      created_at_ms: existingChat.created_at_ms, sources: [], images: [], activity: [], attachments: [],
    }],
  } }));
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: {
      writeText: () => Promise.reject(new DOMException("Permission denied", "NotAllowedError")),
    } });
    document.execCommand = () => false;
  });
  await page.goto(`/c/${existingChat.id}`);
  const reply = page.locator(".row.assistant");
  const copy = reply.getByRole("button", { name: "Copy", exact: true });
  await expect(reply.getByRole("cell", { name: "Pelican", exact: true })).toBeVisible();
  await copy.focus();
  await page.keyboard.press("Enter");
  await expect(reply.getByRole("alert")).toContainText("Could not copy");
  await expect(copy).toBeFocused();
  await expect(reply.getByRole("button", { name: "Copied" })).toHaveCount(0);
  // On an HTTP-hosted page navigator.clipboard can be absent. Exercise the
  // legacy browser path and confirm it copies the original Markdown, not HTML.
  await page.evaluate(() => {
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: undefined });
    document.execCommand = (command) => {
      if (command !== "copy") return false;
      (window as unknown as { fallbackText: string }).fallbackText = (document.activeElement as HTMLTextAreaElement).value;
      return true;
    };
  });
  await copy.click();
  await expect(reply.getByRole("button", { name: "Copied", exact: true })).toBeVisible();
  await expect(reply.getByRole("alert")).toHaveCount(0);
  expect(await page.evaluate(() => (window as unknown as { fallbackText: string }).fallbackText)).toBe(answer);
});
