import { test, expect, existingChat } from "./fixtures";

test("a failed second chat list load does not discard the first", async ({ page }) => {
  let requests = 0;
  let failed!: () => void;
  const secondFailed = new Promise<void>((resolve) => { failed = resolve; });
  await page.route("**/api/chats", async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    if (++requests > 1) {
      await route.fulfill({ status: 500, json: { message: "Not now" } });
      return failed();
    }
    // The page asks again when its event stream opens, and that request fails first.
    await secondFailed;
    await route.fulfill({ json: { chats: [existingChat], mcp_servers: [] } });
  });
  await page.goto("/");
  await expect(page.getByRole("link", { name: existingChat.title! })).toBeVisible();
  await page.getByRole("textbox", { name: "Message", exact: true }).fill("Hello");
  await expect(page.getByRole("button", { name: "Send message" })).toBeEnabled();
});
