import { test, expect, existingChat } from "./fixtures";

test("attachments beyond a truncated file listing can be opened without calling them deleted", async ({ page }) => {
  const base = `**/api/chats/${existingChat.id}`;
  await page.route(base, (route) => route.fulfill({ json: { chat: existingChat, previews: {}, messages: [{
    id: "user-message", chat_id: existingChat.id, role: "user", text: "My files", status: "complete",
    reason: null, created_at_ms: existingChat.created_at_ms, sources: [], images: [], activity: [],
    attachments: ["z-note.txt", "z-big.bin", "z-gone.txt", "z-retry.txt"].map((path) => ({ path, size: 20 })),
  }] } }));
  await page.route(`${base}/files`, (route) => route.fulfill({ json: {
    files: Array.from({ length: 500 }, (_, i) => ({ path: `a${i}.txt`, size: 1, modified_at_ms: 1 })), more: true,
  } }));
  let retryFails = true;
  // Count cancellations after response headers, not requests: React may remount the
  // viewer and start an extra request which cleanup immediately aborts.
  await page.addInitScript(() => {
    const tracked = window as unknown as { largeHeaderAborts: number };
    tracked.largeHeaderAborts = 0;
    const originalFetch = window.fetch.bind(window);
    window.fetch = async (input, init) => {
      const response = await originalFetch(input, init);
      if (String(input).includes("/z-big.bin") && init?.signal) {
        const signal = init.signal;
        if (signal.aborted) tracked.largeHeaderAborts++;
        else signal.addEventListener("abort", () => { tracked.largeHeaderAborts++; }, { once: true });
      }
      return response;
    };
  });
  await page.route(`${base}/files/*`, (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path.endsWith("/z-gone.txt")) return route.fulfill({ status: 404 });
    if (path.endsWith("/z-retry.txt") && retryFails) return route.fulfill({ status: 503 });
    if (path.endsWith("/z-big.bin")) return route.fulfill({ body: Buffer.alloc(2 * 1024 * 1024, 65) });
    return route.fulfill({ contentType: "text/plain", body: "trip notes: pelican" });
  });
  await page.goto(`/c/${existingChat.id}`);
  const panel = page.getByRole("complementary", { name: "Files" });
  const open = (name: string) => page.getByRole("button", { name: new RegExp(name.replace(".", "\\.")) }).click();
  const close = () => panel.getByRole("button", { name: "Close files" }).click();
  await open("z-note.txt");
  await expect(panel).toContainText("trip notes: pelican");
  await expect(panel.getByRole("link", { name: "Download", exact: true })).toHaveAttribute("href", `/api/chats/${existingChat.id}/files/z-note.txt`);
  await close();
  await open("z-big.bin");
  await expect(panel).toContainText("This file is too large to show here. 2.0 MB.");
  await expect(panel.getByRole("link", { name: "Download", exact: true })).toBeVisible();
  await expect.poll(() => page.evaluate(() => (window as unknown as { largeHeaderAborts: number }).largeHeaderAborts)).toBeGreaterThan(0);
  await close();
  await open("z-gone.txt");
  await expect(panel).toContainText("This file is no longer in the folder.");
  await close();
  await open("z-retry.txt");
  await expect(panel.getByRole("alert")).toContainText("Could not load");
  await expect(panel).not.toContainText("no longer in the folder");
  retryFails = false;
  await panel.getByRole("button", { name: "Retry" }).click();
  await expect(panel).toContainText("trip notes: pelican");
});
