import { test, expect, existingChat } from "./fixtures";

test("a failed model catalog load is explained and can recover without reloading the page", async ({ page }) => {
  let fail = true;
  let attempts = 0;
  await page.route("**/api/models", async (route) => {
    attempts++;
    if (fail) return route.fulfill({ status: 503, json: { error: "offline", message: "Model service unavailable" } });
    return route.fallback();
  });
  await page.goto(`/c/${existingChat.id}`);
  await expect(page.getByText("This conversation stays visible when the sidebar is collapsed.")).toBeVisible();
  const picker = page.locator(".picker-button");
  await expect(picker).toBeDisabled();
  await expect(page.getByRole("alert").filter({ hasText: "Could not load models" })).toContainText("Model service unavailable");
  const before = attempts;
  await page.getByRole("button", { name: "Retry models" }).click();
  await expect.poll(() => attempts).toBeGreaterThan(before);
  await expect(page.getByRole("button", { name: "Retry models" })).toBeVisible();

  // Connectivity returns while the page is in the background; foregrounding must retry.
  fail = false;
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(picker).toBeEnabled();
  await expect(page.getByRole("button", { name: "Retry models" })).toHaveCount(0);
  await picker.click();
  await expect(page.getByRole("dialog", { name: "Models" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Test 1, medium effort" })).toBeVisible();
});
