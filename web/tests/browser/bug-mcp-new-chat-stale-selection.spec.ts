import { test, expect, existingChat } from "./fixtures";

test("a new chat can be sent after a disabled MCP server is removed", async ({ page }) => {
  // Like a Covalent restart with a changed COVALENT_MCP_SERVERS, the next bootstrap
  // has only beta. Keep the page and its unsent draft open across the change.
  let servers = ["alpha", "beta"];
  let created: unknown;
  await page.route("**/api/chats", (route) => {
    if (route.request().method() === "GET") {
      return route.fulfill({ json: { chats: [], mcp_servers: servers } });
    }
    created = route.request().postDataJSON();
    const disabled = (created as { mcp_disabled?: string[] }).mcp_disabled ?? [];
    if (disabled.some((name) => !servers.includes(name))) {
      return route.fulfill({ status: 400, json: { code: "invalid_server", message: "Invalid MCP selection." } });
    }
    return route.fulfill({ json: { chat: { ...existingChat, mcp_disabled: disabled } } });
  });
  await page.route(`**/api/chats/${existingChat.id}/messages`, (route) =>
    route.fulfill({ status: 409, json: { code: "busy", message: "Message reached the chat" } }));
  await page.route(`**/api/chats/${existingChat.id}/mcp-consent`, (route) => route.fulfill({ json: { pending: null } }));

  await page.goto("/");
  await page.getByRole("button", { name: "MCP 2/2" }).click();
  await page.getByRole("switch", { name: "alpha" }).click();
  await page.getByRole("switch", { name: "beta" }).click();
  await page.getByRole("button", { name: "Close MCP servers" }).click();
  await page.getByRole("textbox", { name: "Message", exact: true }).fill("Hello after restart");
  servers = ["beta"];
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(page.getByRole("button", { name: "MCP 0/1" })).toBeVisible();
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.getByRole("alert")).toContainText("Message reached the chat");
  expect(created).toMatchObject({ mcp_disabled: ["beta"] });
});
