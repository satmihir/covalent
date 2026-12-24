import { test, expect, existingChat } from "./fixtures";

test("a BMP attachment opens as a picture in the files panel", async ({ page }) => {
  // A valid one-pixel red BMP, like a screenshot or picture uploaded by the owner.
  const bmp = Buffer.from("Qk06AAAAAAAAADYAAAAoAAAAAQAAAAEAAAABABgAAAAAAAQAAAAAAAAAAAAAAAAAAAAAAAAAAAD/AA==", "base64");
  await page.route(`**/api/chats/${existingChat.id}`, (route) => route.fulfill({ json: {
    chat: existingChat, previews: {}, messages: [{
      id: "user", chat_id: existingChat.id, role: "user", text: "Here is the picture.",
      status: "complete", reason: null, created_at_ms: existingChat.created_at_ms,
      sources: [], images: [], activity: [], attachments: [{ path: "red.bmp", size: bmp.length }],
    }],
  } }));
  await page.route(`**/api/chats/${existingChat.id}/files`, (route) => route.fulfill({ json: {
    files: [{ path: "red.bmp", size: bmp.length, modified_at_ms: 1 }], more: false,
  } }));
  await page.route(`**/api/chats/${existingChat.id}/files/red.bmp*`, (route) => route.fulfill({
    status: 200, contentType: "image/bmp", body: bmp,
  }));
  await page.goto(`/c/${existingChat.id}`);
  const thumbnail = page.locator(".attached-item img[alt='red.bmp']");
  await expect(thumbnail).toBeVisible();
  await expect.poll(() => thumbnail.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(1);
  await thumbnail.click();
  const panel = page.getByRole("complementary", { name: "Files" });
  const image = panel.getByRole("img", { name: "red.bmp" });
  await expect(image).toBeVisible();
  await expect.poll(() => image.evaluate((img: HTMLImageElement) => img.naturalWidth)).toBe(1);
  await expect(panel.getByRole("link", { name: "Download", exact: true })).toBeVisible();
});
