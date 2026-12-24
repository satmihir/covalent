import {
  test, expect, existingChat, sidebarToggle, expectSidebarControl, expectMainWidth,
  expectPhoneDrawerClosed, captureLayoutEvidence,
} from "./fixtures";

// Both hosts use the same web sidebar: the native bridge only supplies voice controls.
for (const nativeBridge of [false, true]) {
  test.describe(nativeBridge ? "native bridge simulation" : "browser", () => {
    test.use({ nativeBridge });

    test("collapse and reopen preserve the conversation, draft, focus, and 260px of usable space", async ({ page }, testInfo) => {
      const width = page.viewportSize()!.width;
      await page.goto(`/c/${existingChat.id}`);
      const sidebar = page.locator("#chat-sidebar");
      const toggle = sidebarToggle(page);
      const draft = page.getByRole("textbox", { name: "Message", exact: true });
      await expect(page.getByText("This conversation stays visible when the sidebar is collapsed.")).toBeVisible();
      await draft.fill("Keep this unsent draft through every toggle.");
      await expect(sidebar).toBeVisible();
      await expect(toggle).toHaveAccessibleName("Collapse sidebar");
      await expectSidebarControl(page, true);
      await expectMainWidth(page, width - 260);
      const originalButton = await toggle.elementHandle();
      await captureLayoutEvidence(page, testInfo, "conversation-expanded");

      await toggle.click();
      await expect(toggle).toHaveAccessibleName("Open sidebar");
      await expectSidebarControl(page, false);
      await expect(toggle).toBeFocused();
      await expect(sidebar).toBeHidden();
      await expect(page.getByRole("link", { name: existingChat.title! })).toHaveCount(0);
      await expect(sidebar.getByRole("button")).toHaveCount(0);
      await expectMainWidth(page, width);
      await expect(draft).toHaveValue("Keep this unsent draft through every toggle.");
      await expect(page.getByText("This conversation stays visible when the sidebar is collapsed.")).toBeVisible();
      await captureLayoutEvidence(page, testInfo, "conversation-collapsed");

      // Walk past visible controls; hidden sidebar links/buttons must not receive Tab.
      for (let i = 0; i < 12; i++) {
        await page.keyboard.press("Tab");
        expect(await sidebar.evaluate((el) => el.contains(document.activeElement))).toBe(false);
      }
      await toggle.focus();
      await page.keyboard.press("Enter");
      await expect(toggle).toHaveAccessibleName("Collapse sidebar");
      await expectSidebarControl(page, true);
      await expect(toggle).toBeFocused();
      await expect(sidebar).toBeVisible();
      await expectMainWidth(page, width - 260);

      await page.keyboard.press("Space");
      await expect(toggle).toHaveAccessibleName("Open sidebar");
      await expectSidebarControl(page, false);
      await expect(toggle).toBeFocused();
      await expect(sidebar).toBeHidden();
      await expectMainWidth(page, width);
      await page.keyboard.press("Space");
      await expectSidebarControl(page, true);
      await expect(toggle).toBeFocused();
      expect(await toggle.evaluate((el, original) => el === original, originalButton!)).toBe(true);
      await expect(draft).toHaveValue("Keep this unsent draft through every toggle.");
      await expectMainWidth(page, width - 260);
      await captureLayoutEvidence(page, testInfo, "conversation-reopened");
    });

    test("reopened sidebar still selects chats, opens files and personalization, and starts a new chat", async ({ page }, testInfo) => {
      const width = page.viewportSize()!.width;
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
      await expectMainWidth(page, width - 260 - 380);
      await captureLayoutEvidence(page, testInfo, "files-expanded");
      await page.getByRole("button", { name: "Collapse sidebar" }).click();
      await expectMainWidth(page, width - 380);
      await expect(selectedFile).toBeVisible();
      await captureLayoutEvidence(page, testInfo, "files-collapsed");
      await page.getByRole("button", { name: "Open sidebar" }).click();
      await expectMainWidth(page, width - 260 - 380);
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
      await expectSidebarControl(page, true);
      await expectMainWidth(page, width - 260);
    });

    test("file selection, conversation, and draft survive phone overlay transitions and return", async ({ page }, testInfo) => {
      const width = page.viewportSize()!.width;
      await page.goto(`/c/${existingChat.id}`);
      const conversation = page.getByText("This conversation stays visible when the sidebar is collapsed.");
      const draft = page.getByRole("textbox", { name: "Message", exact: true });
      await expect(conversation).toBeVisible();
      await draft.fill("Keep this draft and selected file across responsive transitions.");
      await page.getByRole("button", { name: "Files", exact: true }).click();
      await page.getByRole("button", { name: /example\.txt/ }).click();
      const selectedFile = page.getByText("Browser fixture file.", { exact: true });
      await expect(selectedFile).toBeVisible();
      await sidebarToggle(page).click();
      await expectMainWidth(page, width - 380);

      await page.setViewportSize({ width: 390, height: 844 });
      await expectPhoneDrawerClosed(page);
      await expect(selectedFile).toBeVisible();
      await expectMainWidth(page, 390);
      await expect.poll(() => page.locator(".files").evaluate((el) => {
        const rect = el.getBoundingClientRect();
        return { left: rect.left, width: rect.width, height: rect.height };
      })).toEqual({ left: 0, width: 390, height: 844 });
      await expect(draft).toHaveValue("Keep this draft and selected file across responsive transitions.");
      await expect(page).toHaveURL(`/c/${existingChat.id}`);
      await captureLayoutEvidence(page, testInfo, "files-phone-overlay");

      await page.setViewportSize({ width, height: 900 });
      await expectSidebarControl(page, true);
      await expect(selectedFile).toBeVisible();
      await expectMainWidth(page, width - 260 - 380);
      await captureLayoutEvidence(page, testInfo, "files-after-phone");

      // Close the full-screen mobile files overlay to inspect the underlying conversation.
      await page.setViewportSize({ width: 390, height: 844 });
      await expectPhoneDrawerClosed(page);
      await expect(selectedFile).toBeVisible();
      await page.getByRole("button", { name: "Close files" }).click();
      await expect(page.locator(".files")).toHaveCount(0);
      await expect(conversation).toBeVisible();
      await expect(draft).toHaveValue("Keep this draft and selected file across responsive transitions.");
      await expectMainWidth(page, 390);
      await captureLayoutEvidence(page, testInfo, "conversation-after-files-overlay");
      await page.setViewportSize({ width, height: 900 });
      await expect(conversation).toBeVisible();
      await expectMainWidth(page, width - 260);
      await page.getByRole("button", { name: "Files", exact: true }).click();
      // Closing the panel must not silently clear the selected file on resize/reopen.
      await expect(selectedFile).toBeVisible();
      await expectMainWidth(page, width - 260 - 380);
      await expect(draft).toHaveValue("Keep this draft and selected file across responsive transitions.");
    });

    test("persistent resizing preserves collapse, focused controls, and focused sidebar links across the old cutoff", async ({ page }) => {
      await page.goto("/");
      const toggle = sidebarToggle(page);
      const originalButton = await toggle.elementHandle();
      const draft = page.getByRole("textbox", { name: "Message", exact: true });
      await draft.fill("A draft survives responsive changes.");
      await toggle.click();
      for (const width of [1440, 1441, 1920, 1280, 769, 1920]) {
        await page.setViewportSize({ width, height: 900 });
        await expectSidebarControl(page, false);
        await expect(toggle).toHaveAccessibleName("Open sidebar");
        await expect(toggle).toBeFocused();
        await expect(page.locator("#chat-sidebar")).toBeHidden();
        await expectMainWidth(page, width);
        expect(await toggle.evaluate((el, original) => el === original, originalButton!)).toBe(true);
      }
      await page.keyboard.press("Enter");
      const chatLink = page.getByRole("link", { name: existingChat.title! });
      await chatLink.focus();
      for (const width of [1441, 1440, 1280, 1920]) {
        await page.setViewportSize({ width, height: 900 });
        await expectSidebarControl(page, true);
        await expect(chatLink).toBeVisible();
        await expect(chatLink).toBeFocused();
        await expectMainWidth(page, width - 260);
      }
      await expect(draft).toHaveValue("A draft survives responsive changes.");
    });

    test("crossing the drawer boundary keeps the same focused control and resets persistent collapse", async ({ page }, testInfo) => {
      const width = page.viewportSize()!.width;
      await page.goto("/");
      const toggle = sidebarToggle(page);
      const originalButton = await toggle.elementHandle();
      const draft = page.getByRole("textbox", { name: "Message", exact: true });
      await draft.fill("Keep this draft across the drawer boundary.");
      await toggle.click();
      await page.setViewportSize({ width: 768, height: 900 });
      await expectPhoneDrawerClosed(page);
      await expectMainWidth(page, 768);
      await expect(toggle).toBeFocused();
      await expect(toggle).toHaveAccessibleName("Open sidebar");
      expect(await toggle.evaluate((el, original) => el === original, originalButton!)).toBe(true);
      await captureLayoutEvidence(page, testInfo, "drawer-boundary-closed");

      // Crossing 768 -> 769 resets a persistent collapse without replacing its control.
      await page.setViewportSize({ width: 769, height: 900 });
      await expectSidebarControl(page, true);
      await expect(toggle).toHaveAccessibleName("Collapse sidebar");
      await expect(toggle).toBeFocused();
      await expectMainWidth(page, 509);
      await page.setViewportSize({ width: 390, height: 844 });
      await expectPhoneDrawerClosed(page);
      await expect(toggle).toBeFocused();
      await expectMainWidth(page, 390);
      await captureLayoutEvidence(page, testInfo, "phone-drawer-closed");
      await page.keyboard.press("Enter");
      await expectSidebarControl(page, true);
      await expect(page.locator(".scrim")).toBeVisible();
      await expect.poll(() => page.locator("#chat-sidebar").evaluate((el) => el.getBoundingClientRect().left)).toBe(0);
      await expectMainWidth(page, 390);
      await captureLayoutEvidence(page, testInfo, "phone-drawer-open");
      await page.getByRole("link", { name: existingChat.title! }).click();
      await expectPhoneDrawerClosed(page);
      await expectMainWidth(page, 390);
      // The new chat keeps its own draft; the opened chat has none yet.
      await expect(draft).toHaveValue("");
      await draft.fill("Keep this draft across the drawer boundary.");
      await toggle.focus();
      await page.setViewportSize({ width, height: 900 });
      await expectSidebarControl(page, true);
      await expect(page.locator("#chat-sidebar")).toBeVisible();
      await expectMainWidth(page, width - 260);
      await expect(draft).toHaveValue("Keep this draft across the drawer boundary.");
      expect(await toggle.evaluate((el, original) => el === original, originalButton!)).toBe(true);
    });

    test("focused sidebar links stay visible when persistent layout becomes a drawer and back", async ({ page }) => {
      const width = page.viewportSize()!.width;
      await page.goto("/");
      const chatLink = page.getByRole("link", { name: existingChat.title! });
      await chatLink.focus();
      await page.setViewportSize({ width: 768, height: 900 });
      await expectSidebarControl(page, true);
      await expect(page.locator(".scrim")).toBeVisible();
      await expect(chatLink).toBeFocused();
      await expect.poll(() => page.locator("#chat-sidebar").evaluate((el) => el.getBoundingClientRect().left)).toBe(0);
      await expectMainWidth(page, 768);
      await page.setViewportSize({ width: 769, height: 900 });
      await expectSidebarControl(page, true);
      await expect(chatLink).toBeFocused();
      await expectMainWidth(page, 509);
      await expect(page.locator(".scrim")).not.toBeVisible();
      await page.setViewportSize({ width, height: 900 });
      await expect(chatLink).toBeFocused();
      await expectMainWidth(page, width - 260);
      await chatLink.click();
      await expect(page).toHaveURL(`/c/${existingChat.id}`);
    });

    test("every persistent width has exactly one functional control, including above 1440px", async ({ page }) => {
      await page.goto("/");
      for (const width of [769, 1280, 1440, 1441, 1920]) {
        await page.setViewportSize({ width, height: 900 });
        await expectSidebarControl(page, true);
        await expect(sidebarToggle(page)).toHaveAccessibleName("Collapse sidebar");
        await expectMainWidth(page, width - 260);
        await sidebarToggle(page).click();
        await expectSidebarControl(page, false);
        await expectMainWidth(page, width);
        await sidebarToggle(page).click();
        await expectSidebarControl(page, true);
        await expectMainWidth(page, width - 260);
      }
      await page.setViewportSize({ width: 768, height: 900 });
      await expectPhoneDrawerClosed(page);
      await expectMainWidth(page, 768);
    });

    test.describe("empty chat history", () => {
      test.use({ emptyChats: true });
      test("can collapse and reopen without losing the welcome screen or draft", async ({ page }, testInfo) => {
        const width = page.viewportSize()!.width;
        await page.goto("/");
        await expect(page.getByText("Your chats will appear here.")).toBeVisible();
        await page.getByRole("textbox", { name: "Message", exact: true }).fill("First message draft");
        await expectMainWidth(page, width - 260);
        await captureLayoutEvidence(page, testInfo, "empty-expanded");
        await sidebarToggle(page).click();
        await expect(page.getByRole("heading", { name: "What can I help with?" })).toBeVisible();
        await expectMainWidth(page, width);
        await captureLayoutEvidence(page, testInfo, "empty-collapsed");
        await sidebarToggle(page).click();
        await expect(page.getByText("Your chats will appear here.")).toBeVisible();
        await expect(page.getByRole("textbox", { name: "Message", exact: true })).toHaveValue("First message draft");
        await expectMainWidth(page, width - 260);
        await captureLayoutEvidence(page, testInfo, "empty-reopened");
      });
    });
  });
}
