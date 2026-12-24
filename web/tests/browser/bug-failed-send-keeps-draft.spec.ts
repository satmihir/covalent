import { test, expect, existingChat } from "./fixtures";

test("a failed send preserves the next draft typed during the request", async ({ page }) => {
  let release!: () => void;
  const hold = new Promise<void>((resolve) => { release = resolve; });
  let started!: () => void;
  const requestStarted = new Promise<void>((resolve) => { started = resolve; });
  await page.route(`**/api/chats/${existingChat.id}/messages`, async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    started();
    await hold;
    await route.fulfill({ status: 500, json: { error: "send_failed", message: "Send failed" } });
  });
  await page.goto(`/c/${existingChat.id}`);
  await expect(page.getByText("This conversation stays visible when the sidebar is collapsed.")).toBeVisible();
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  await draft.fill("First message");
  await draft.press("Enter");
  await requestStarted;
  await draft.fill("Next message I am writing");
  release();
  await expect(page.getByText("Send failed")).toBeVisible();
  await expect(draft).toHaveValue("First message\n\nNext message I am writing");
});
