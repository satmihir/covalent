import { test, expect, existingChat } from "./fixtures";

test("a new-chat draft keeps its disabled MCP servers when navigating away and back", async ({ page }) => {
  const created = { ...existingChat, id: "2222222222222222", title: "Created chat", mcp_disabled: ["private"] };
  let createdWith: unknown;
  await page.route("**/api/chats", async (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: { chats: [existingChat], mcp_servers: ["private"] } });
    createdWith = route.request().postDataJSON();
    return route.fulfill({ json: { chat: created } });
  });
  await page.route(`**/api/chats/${existingChat.id}/mcp-consent`, (route) => route.fulfill({ json: { pending: null } }));
  await page.route(`**/api/chats/${created.id}/mcp-consent`, (route) => route.fulfill({ json: { pending: null } }));
  await page.route(`**/api/chats/${created.id}/messages`, (route) => route.fulfill({ status: 503, json: { message: "Message reached server" } }));

  await page.goto("/");
  await page.getByRole("button", { name: "MCP 1/1" }).click();
  await page.getByRole("switch", { name: "private" }).uncheck();
  await page.getByRole("button", { name: "Close MCP servers" }).click();
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  await draft.fill("This draft must not use my private server");
  await page.getByRole("link", { name: existingChat.title! }).click();
  await page.getByRole("button", { name: "New chat", exact: true }).first().click();
  await expect(draft).toHaveValue("This draft must not use my private server");
  await page.getByRole("button", { name: "MCP 0/1" }).click();
  await expect(page.getByRole("switch", { name: "private" })).not.toBeChecked();
  await page.getByRole("button", { name: "Close MCP servers" }).click();
  await page.getByRole("button", { name: "Send message" }).click();
  await expect(page.getByText("Message reached server")).toBeVisible();
  expect(createdWith).toMatchObject({ mcp_disabled: ["private"] });

  // The choice belongs to this draft, not every new chat thereafter.
  await page.getByRole("button", { name: "New chat", exact: true }).first().click();
  await expect(page.getByRole("button", { name: "MCP 1/1" })).toBeVisible();
});
