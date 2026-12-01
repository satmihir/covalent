import { test, expect, existingChat, expectMainWidth, expectPhoneDrawerClosed } from "./fixtures";

test("screen-type layout and ordinary sidebar navigation remain available", async ({ page }, testInfo) => {
  const phone = testInfo.project.name === "Phone";
  const laptop = testInfo.project.name === "Laptop";
  const width = testInfo.project.use.viewport!.width;
  await page.goto("/");
  await expect(page.getByRole("heading", { name: "What can I help with?" })).toBeVisible();
  await expectMainWidth(page, phone ? width : width - 260);
  if (phone) {
    await expectPhoneDrawerClosed(page);
    await expect(page.getByRole("button", { name: "Collapse sidebar" })).toHaveCount(0);
    await page.getByRole("button", { name: "Open sidebar" }).click();
    await expect(page.locator(".scrim")).toBeVisible();
    await expect.poll(() => page.locator("#chat-sidebar").evaluate((el) => el.getBoundingClientRect().left)).toBe(0);
  } else {
    await expect(page.locator("#chat-sidebar")).toBeVisible();
    await expect(page.locator(".scrim")).not.toBeVisible();
    await expect(page.getByRole("button", { name: "Collapse sidebar" })).toHaveCount(laptop ? 1 : 0);
    await expect(page.getByRole("button", { name: "Open sidebar" })).toHaveCount(0);
  }
  await page.getByRole("link", { name: existingChat.title! }).click();
  await expect(page).toHaveURL(`/c/${existingChat.id}`);
  await expect(page.getByText("This conversation stays visible when the sidebar is collapsed.")).toBeVisible();
  if (phone) {
    await expectPhoneDrawerClosed(page);
    // The mobile New chat action stays in the top bar, independent of the drawer.
    await page.locator(".topbar").getByRole("button", { name: "New chat", exact: true }).click();
  } else {
    await page.locator("#chat-sidebar").getByRole("button", { name: "New chat", exact: true }).click();
  }
  await expect(page).toHaveURL("/");
  await expect(page.getByRole("heading", { name: "What can I help with?" })).toBeVisible();
  await expectMainWidth(page, phone ? width : width - 260);
});
