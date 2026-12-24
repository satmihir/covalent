import { test, expect } from "./fixtures";

test("personalization fields cannot be edited while their save is pending", async ({ page }) => {
  let release!: () => void;
  const hold = new Promise<void>((resolve) => { release = resolve; });
  let started!: () => void;
  const saving = new Promise<void>((resolve) => { started = resolve; });
  await page.route("**/api/personalization", async (route) => {
    if (route.request().method() !== "PUT") return route.fallback();
    started();
    await hold;
    await route.fallback();
  });
  await page.goto("/");
  await page.getByRole("button", { name: "Personalization" }).click();
  const nickname = page.getByLabel("Nickname");
  await expect(nickname).toBeEnabled();
  await nickname.fill("Original nickname");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await saving;
  // Otherwise a user can type new work which the successful request does not contain,
  // and the dialog closes as though that work were saved.
  await expect(nickname).toBeDisabled();
  await expect(page.getByLabel("Occupation")).toBeDisabled();
  await expect(page.getByLabel("Extra instructions and context for all chats")).toBeDisabled();
  await expect(page.getByLabel("More about you")).toBeDisabled();
  release();
  await expect(page.locator("dialog")).not.toBeVisible();
  await page.getByRole("button", { name: "Personalization" }).click();
  await expect(page.getByLabel("Nickname")).toHaveValue("Original nickname");
});
