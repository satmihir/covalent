import {
  test, expect, existingChat, sidebarToggle, expectSidebarControl,
  expectMainWidth, expectPhoneDrawerClosed, captureLayoutEvidence,
} from "./fixtures";

for (const nativeBridge of [false, true]) {
  test.describe(nativeBridge ? "native bridge simulation" : "browser", () => {
    test.use({ nativeBridge });

    test("layout-based controls and ordinary sidebar navigation remain available", async ({ page }, testInfo) => {
      const width = page.viewportSize()!.width;
      const phone = width <= 768;
      await page.goto("/");
      await expect(page.getByRole("heading", { name: "What can I help with?" })).toBeVisible();
      await expectMainWidth(page, phone ? width : width - 260);
      if (phone) {
        await expectPhoneDrawerClosed(page);
        await expect(page.getByRole("button", { name: "Collapse sidebar" })).toHaveCount(0);
        await captureLayoutEvidence(page, testInfo, "phone-closed");
        await sidebarToggle(page).click();
        await expectSidebarControl(page, true);
        await expect(page.locator("#chat-sidebar")).toHaveJSProperty("inert", false);
        await expect(page.locator(".scrim")).toBeVisible();
        await expect.poll(() => page.locator("#chat-sidebar").evaluate((el) => el.getBoundingClientRect().left)).toBe(0);
        await expectMainWidth(page, width);
        await captureLayoutEvidence(page, testInfo, "phone-open");
        // Pointer dismissal must also return focus from the drawer before it becomes inert.
        await page.getByRole("link", { name: existingChat.title! }).focus();
        await page.locator(".scrim").click({ position: { x: width - 8, y: 400 } });
        await expectPhoneDrawerClosed(page);
        await expect(sidebarToggle(page)).toBeFocused();
        await sidebarToggle(page).click();
        await expectSidebarControl(page, true);
      } else {
        await expect(page.locator("#chat-sidebar")).toBeVisible();
        await expect(page.locator(".scrim")).not.toBeVisible();
        await expectSidebarControl(page, true);
        await expect(sidebarToggle(page)).toHaveAccessibleName("Collapse sidebar");
      }
      await page.getByRole("link", { name: existingChat.title! }).click();
      await expect(page).toHaveURL(`/c/${existingChat.id}`);
      await expect(page.getByText("This conversation stays visible when the sidebar is collapsed.")).toBeVisible();
      if (phone) {
        await expectPhoneDrawerClosed(page);
        // Chat navigation intentionally focuses the composer (Composer.tsx), not
        // the closed drawer. Scrim dismissal above returns to the menu instead.
        await expect(page.getByRole("textbox", { name: "Message", exact: true })).toBeFocused();
        for (let i = 0; i < 6; i++) {
          await page.keyboard.press("Tab");
          expect(await page.locator("#chat-sidebar").evaluate((el) => el.contains(document.activeElement))).toBe(false);
        }
        await captureLayoutEvidence(page, testInfo, "phone-chat-selected");
        // The mobile New chat action stays in the top bar, independent of the drawer.
        await page.locator(".topbar").getByRole("button", { name: "New chat", exact: true }).click();
      } else {
        await page.locator("#chat-sidebar").getByRole("button", { name: "New chat", exact: true }).click();
      }
      await expect(page).toHaveURL("/");
      await expect(page.getByRole("heading", { name: "What can I help with?" })).toBeVisible();
      await expectMainWidth(page, phone ? width : width - 260);
      await expectSidebarControl(page, !phone);
    });
  });
}
