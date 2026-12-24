import { test, expect, existingChat } from "./fixtures";

test("a failed file read is not reported as a non-text file and can be retried", async ({ page }) => {
  const base = `**/api/chats/${existingChat.id}/files`;
  await page.route(base, (route) => route.fulfill({ json: { files: [
    { path: "example.txt", size: 21, modified_at_ms: 1 },
    { path: "binary.bin", size: 3, modified_at_ms: 1 },
  ], more: false } }));
  let reads = 0;
  let failing = true;
  await page.route(`${base}/example.txt*`, (route) => {
    reads++;
    return failing
      ? route.fulfill({ status: 503, body: "temporarily unavailable" })
      : route.fulfill({ contentType: "text/plain", body: "Browser fixture file." });
  });
  await page.route(`${base}/binary.bin*`, (route) => route.fulfill({ body: Buffer.from([0xff, 0, 1]) }));

  await page.goto(`/c/${existingChat.id}`);
  await page.getByRole("button", { name: "Files", exact: true }).click();
  const panel = page.getByRole("complementary", { name: "Files" });
  await panel.getByRole("button", { name: /example\.txt/ }).click();
  // A transient network or server failure says nothing about the file's contents.
  await expect(panel.getByRole("alert")).toBeVisible();
  await expect(panel.getByText("This file is not text.", { exact: false })).toHaveCount(0);
  const readsBeforeRetry = reads;
  failing = false;
  await panel.getByRole("button", { name: "Retry" }).click();
  await expect(panel.getByText("Browser fixture file.")).toBeVisible();
  expect(reads).toBeGreaterThan(readsBeforeRetry);

  // An actual undecodable file still receives the non-text explanation.
  await panel.getByRole("button", { name: "Back to files" }).click();
  await panel.getByRole("button", { name: /binary\.bin/ }).click();
  await expect(panel.getByText("This file is not text.", { exact: false })).toBeVisible();
});
