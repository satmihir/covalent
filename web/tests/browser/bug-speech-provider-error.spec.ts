import { test, expect, existingChat } from "./fixtures";

test("a broken speech body reports an error and resets the speaker", async ({ page }) => {
  await page.route("**/api/voice", (route) => route.fulfill({ json: { available: true } }));
  await page.addInitScript(() => {
    const original = window.fetch;
    window.fetch = (input, init) => {
      if (!String(input).endsWith("/speech")) return original(input, init);
      return Promise.resolve(new Response(new ReadableStream({
        start(controller) {
          controller.enqueue(new Uint8Array(4800));
          (window as unknown as { breakSpeech: () => void }).breakSpeech = () => controller.error(new TypeError("network terminated"));
        },
      })));
    };
  });
  await page.goto(`/c/${existingChat.id}`);
  await page.getByRole("button", { name: "Read aloud" }).click();
  await expect(page.getByRole("button", { name: "Stop reading" })).toBeVisible();
  await page.waitForFunction(() => typeof (window as unknown as { breakSpeech?: () => void }).breakSpeech === "function");
  await page.evaluate(() => (window as unknown as { breakSpeech: () => void }).breakSpeech());
  await expect(page.getByText("Reading aloud failed. Please try again.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Read aloud" })).toBeVisible();
});
