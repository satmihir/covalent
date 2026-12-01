import { test, expect, existingChat, expectMainWidth, expectPhoneDrawerClosed, captureLayoutEvidence } from "./fixtures";

test("collapse and reopen preserve the conversation, draft, focus, and 260px of usable space", async ({ page }, testInfo) => {
  await page.goto(`/c/${existingChat.id}`);
  const sidebar = page.locator("#chat-sidebar");
  const toggle = page.getByRole("button", { name: /^(Collapse|Open) sidebar$/ });
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  await expect(page.getByText("This conversation stays visible when the sidebar is collapsed.")).toBeVisible();
  await draft.fill("Keep this unsent draft through every toggle.");
  await expect(sidebar).toBeVisible();
  await expect(toggle).toHaveAccessibleName("Collapse sidebar");
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(toggle).toHaveAttribute("aria-controls", "chat-sidebar");
  await expectMainWidth(page, 1020);
  const originalButton = await toggle.elementHandle();
  await captureLayoutEvidence(page, testInfo, "conversation-expanded");

  await toggle.click();
  await expect(toggle).toHaveAccessibleName("Open sidebar");
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(toggle).toBeFocused();
  await expect(sidebar).toBeHidden();
  await expect(page.getByRole("link", { name: existingChat.title! })).toHaveCount(0);
  await expect(sidebar.getByRole("button")).toHaveCount(0);
  await expectMainWidth(page, 1280);
  await expect(draft).toHaveValue("Keep this unsent draft through every toggle.");
  await expect(page.getByText("This conversation stays visible when the sidebar is collapsed.")).toBeVisible();

  await captureLayoutEvidence(page, testInfo, "conversation-collapsed");

  // Walk past all visible controls, ensuring hidden sidebar links/buttons cannot receive Tab.
  for (let i = 0; i < 12; i++) {
    await page.keyboard.press("Tab");
    expect(await sidebar.evaluate((el) => el.contains(document.activeElement))).toBe(false);
  }
  await toggle.focus();
  await page.keyboard.press("Enter");
  await expect(toggle).toHaveAccessibleName("Collapse sidebar");
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(toggle).toBeFocused();
  await expect(sidebar).toBeVisible();
  await expectMainWidth(page, 1020);

  await page.keyboard.press("Space");
  await expect(toggle).toHaveAccessibleName("Open sidebar");
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(toggle).toBeFocused();
  await expect(sidebar).toBeHidden();
  await expectMainWidth(page, 1280);
  await page.keyboard.press("Space");
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(toggle).toBeFocused();
  expect(await toggle.evaluate((el, original) => el === original, originalButton!)).toBe(true);
  await expect(draft).toHaveValue("Keep this unsent draft through every toggle.");
  await expectMainWidth(page, 1020);
  await captureLayoutEvidence(page, testInfo, "conversation-reopened");
});

test("reopened sidebar still selects chats, opens files and personalization, and starts a new chat", async ({ page }, testInfo) => {
  await page.goto("/");
  await page.getByRole("button", { name: "Collapse sidebar" }).click();
  await page.getByRole("button", { name: "Open sidebar" }).click();
  await page.getByRole("link", { name: existingChat.title! }).click();
  await expect(page).toHaveURL(`/c/${existingChat.id}`);
  await expect(page.getByText("This conversation stays visible when the sidebar is collapsed.")).toBeVisible();
  await page.getByRole("button", { name: "Files", exact: true }).click();
  await page.getByRole("button", { name: /example\.txt/ }).click();
  const selectedFile = page.getByText("Browser fixture file.", { exact: true });
  await expect(selectedFile).toBeVisible();
  await expectMainWidth(page, 640);
  await captureLayoutEvidence(page, testInfo, "files-expanded");
  await page.getByRole("button", { name: "Collapse sidebar" }).click();
  await expectMainWidth(page, 900);
  await expect(selectedFile).toBeVisible();
  await captureLayoutEvidence(page, testInfo, "files-collapsed");
  await page.getByRole("button", { name: "Open sidebar" }).click();
  await expectMainWidth(page, 640);
  await expect(selectedFile).toBeVisible();
  await captureLayoutEvidence(page, testInfo, "files-reopened");
  await page.getByRole("button", { name: "Close files" }).click();
  await page.getByRole("button", { name: "Personalization", exact: true }).click();
  await page.getByRole("textbox", { name: "Nickname", exact: true }).fill("Browser tester");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await page.getByRole("button", { name: "Personalization", exact: true }).click();
  await expect(page.getByRole("textbox", { name: "Nickname", exact: true })).toHaveValue("Browser tester");
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await page.locator("#chat-sidebar").getByRole("button", { name: "New chat", exact: true }).click();
  await expect(page).toHaveURL("/");
  await expect(page.getByRole("heading", { name: "What can I help with?" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Collapse sidebar" })).toHaveAttribute("aria-expanded", "true");
});

test("returning from Desktop preserves focused sidebar links; Desktop and Phone reentry start expanded", async ({ page }) => {
  await page.goto("/");
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  await draft.fill("A draft survives responsive changes.");
  await page.getByRole("button", { name: "Collapse sidebar" }).click();
  await expectMainWidth(page, 1280);

  await page.setViewportSize({ width: 1920, height: 1080 });
  await expect(page.locator("#chat-sidebar")).toBeVisible();
  await expect(page.getByRole("button", { name: /^(Collapse|Open) sidebar$/ })).toHaveCount(0);
  await expectMainWidth(page, 1660);
  const chatLink = page.getByRole("link", { name: existingChat.title! });
  await chatLink.focus();
  await expect(chatLink).toBeFocused();
  await page.setViewportSize({ width: 1280, height: 800 });
  // Regression: collapse on Laptop -> Desktop -> focus sidebar link -> Laptop.
  // Retaining the old collapsed preference would hide the focused link on reentry.
  await expect(page.locator("#chat-sidebar")).toBeVisible();
  await expect(chatLink).toBeVisible();
  await expect(chatLink).toBeFocused();
  await expect(page.getByRole("button", { name: "Collapse sidebar" })).toHaveAttribute("aria-expanded", "true");
  await expectMainWidth(page, 1020);
  await page.getByRole("button", { name: "Collapse sidebar" }).click();
  await expectMainWidth(page, 1280);

  await page.setViewportSize({ width: 390, height: 844 });
  await expectPhoneDrawerClosed(page);
  await expectMainWidth(page, 390);
  await expect(page.getByRole("button", { name: "Collapse sidebar" })).toHaveCount(0);
  await page.getByRole("button", { name: "Open sidebar" }).click();
  await expect(page.locator(".scrim")).toBeVisible();
  await expect(page.locator("#chat-sidebar")).not.toHaveAttribute("hidden", "");
  await page.getByRole("link", { name: existingChat.title! }).click();
  await expectPhoneDrawerClosed(page);
  await expectMainWidth(page, 390);

  await page.setViewportSize({ width: 1280, height: 800 });
  await expect(page.locator("#chat-sidebar")).toBeVisible();
  await expect(page.getByRole("button", { name: "Collapse sidebar" })).toHaveAttribute("aria-expanded", "true");
  await expectMainWidth(page, 1020);
  await expect(draft).toHaveValue("A draft survives responsive changes.");
});

test("Laptop bounds are inclusive at 769 and 1440 pixels", async ({ page }) => {
  await page.goto("/");
  for (const width of [769, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(page.getByRole("button", { name: "Collapse sidebar" })).toBeVisible();
    await expectMainWidth(page, width - 260);
    await page.getByRole("button", { name: "Collapse sidebar" }).click();
    await expectMainWidth(page, width);
    await page.getByRole("button", { name: "Open sidebar" }).click();
  }
  await page.setViewportSize({ width: 1441, height: 900 });
  await expect(page.getByRole("button", { name: /^(Collapse|Open) sidebar$/ })).toHaveCount(0);
  await expectMainWidth(page, 1181);
  await page.setViewportSize({ width: 768, height: 900 });
  await expectPhoneDrawerClosed(page);
  await expectMainWidth(page, 768);
  await expect(page.getByRole("button", { name: "Open sidebar" })).toBeVisible();
});

test.describe("empty chat history", () => {
  test.use({ emptyChats: true });
  test("can collapse and reopen without losing the welcome screen or draft", async ({ page }, testInfo) => {
    await page.goto("/");
    await expect(page.getByText("Your chats will appear here.")).toBeVisible();
    await page.getByRole("textbox", { name: "Message", exact: true }).fill("First message draft");
    await expectMainWidth(page, 1020);
    await captureLayoutEvidence(page, testInfo, "empty-expanded");
    await page.getByRole("button", { name: "Collapse sidebar" }).click();
    await expect(page.getByRole("heading", { name: "What can I help with?" })).toBeVisible();
    await expectMainWidth(page, 1280);
    await captureLayoutEvidence(page, testInfo, "empty-collapsed");
    await page.getByRole("button", { name: "Open sidebar" }).click();
    await expect(page.getByText("Your chats will appear here.")).toBeVisible();
    await expect(page.getByRole("textbox", { name: "Message", exact: true })).toHaveValue("First message draft");
    await expectMainWidth(page, 1020);
    await captureLayoutEvidence(page, testInfo, "empty-reopened");
  });
});

test.describe("native app bridge", () => {
  test.use({ nativeBridge: true });
  test("never gains the browser Laptop toggle", async ({ page }) => {
    await page.goto("/");
    await expect(page.locator("#chat-sidebar")).toBeVisible();
    await expect(page.getByRole("button", { name: /^(Collapse|Open) sidebar$/ })).toHaveCount(0);
    await expectMainWidth(page, 1020);
    await page.setViewportSize({ width: 390, height: 844 });
    await expectPhoneDrawerClosed(page);
    await page.getByRole("button", { name: "Open sidebar" }).click();
    await expect(page.locator(".scrim")).toBeVisible();
    await page.getByRole("link", { name: existingChat.title! }).click();
    await expectPhoneDrawerClosed(page);
    await page.setViewportSize({ width: 1280, height: 800 });
    await expect(page.locator("#chat-sidebar")).toBeVisible();
    await expect(page.getByRole("button", { name: /^(Collapse|Open) sidebar$/ })).toHaveCount(0);
    await expectMainWidth(page, 1020);
  });
});
