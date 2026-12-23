import type { Page } from "@playwright/test";
import type { GoogleConnection } from "../../src/api";
import { existingChat, expect, google, sidebarToggle, test } from "./fixtures";

/** Serve answers the connection routes from `state`, which a test may change. */
async function serve(page: Page, state: GoogleConnection) {
  const asked: string[][] = [];
  await page.route("**/api/connections", (route) => route.fulfill({ json: { google: state } }));
  await page.route("**/api/connections/google", (route) => {
    if (route.request().method() === "DELETE") {
      state.state = "disconnected";
      state.services = state.services.map((s) => ({ ...s, connected: false }));
      return route.fulfill({ json: { revoked: false } });
    }
    asked.push(route.request().postDataJSON().services);
    return route.fulfill({ json: { url: "https://accounts.google.com/o/oauth2/v2/auth?state=s" } });
  });
  await page.route("https://accounts.google.com/**", (route) => route.fulfill({ contentType: "text/html", body: "Google sign-in" }));
  return asked;
}

async function open(page: Page) {
  await page.goto("/");
  if (await page.locator("#chat-sidebar").evaluate((el) => (el as HTMLElement).inert)) await sidebarToggle(page).click();
  await page.getByRole("button", { name: "Connections" }).click();
  return page.getByRole("dialog", { name: "Connections" });
}

test("picks what chats can read, then leaves for Google's own page", async ({ page }, info) => {
  const asked = await serve(page, structuredClone(google));
  const dialog = await open(page);
  await expect(dialog.getByRole("checkbox")).toHaveCount(3);
  await expect(dialog).toContainText("Gmail starts off in every chat");
  await info.attach("connect", { body: await page.screenshot(), contentType: "image/png" });
  const connect = dialog.getByRole("button", { name: "Connect Google" });
  for (const name of ["Gmail", "Calendar", "Drive"]) await dialog.getByRole("checkbox", { name }).uncheck();
  await expect(connect).toBeDisabled();
  await dialog.getByRole("checkbox", { name: "Calendar" }).check();
  await connect.click();
  await expect(page).toHaveURL(/^https:\/\/accounts\.google\.com\//);
  expect(asked).toEqual([["google-calendar"]]);
});

test("shows the account, an ended sign-in, and a disconnect Google did not confirm", async ({ page }) => {
  const state: GoogleConnection = {
    ...structuredClone(google),
    state: "connected",
    email: "person@example.com",
    services: google.services.map((s) => ({ ...s, connected: s.alias !== "google-drive" })),
  };
  await serve(page, state);
  const dialog = await open(page);
  await expect(dialog).toContainText("person@example.com");
  await expect(dialog.getByRole("checkbox", { name: "Drive" })).not.toBeChecked();
  const change = dialog.getByRole("button", { name: "Change access" });
  await expect(change).toBeDisabled();
  await dialog.getByRole("checkbox", { name: "Drive" }).check();
  await expect(change).toBeEnabled();

  // Coming back to the page reads the state again, as after signing in in Safari.
  state.state = "expired";
  await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
  await expect(dialog.getByRole("alert")).toContainText("Google ended the sign-in");
  await expect(dialog.getByRole("button", { name: "Reconnect Google" })).toBeEnabled();

  await dialog.getByRole("button", { name: "Disconnect" }).click();
  await expect(dialog.getByRole("alert")).toContainText("Google did not confirm");
  await expect(dialog.getByRole("button", { name: "Connect Google" })).toBeEnabled();
});

test("without a Google client it says what to register", async ({ page }) => {
  await serve(page, { ...structuredClone(google), configured: false });
  const dialog = await open(page);
  await expect(dialog.getByText(google.redirect)).toBeVisible();
  await expect(dialog.getByText("COVALENT_GOOGLE_CLIENT_ID")).toBeVisible();
  await expect(dialog.getByRole("checkbox")).toHaveCount(0);
  await expect(dialog.getByRole("button", { name: "Connect Google" })).toHaveCount(0);
});

test("a new chat leaves mail off until it is turned on there", async ({ page }) => {
  const created: unknown[] = [];
  await page.route("**/api/chats", (route) => {
    if (route.request().method() !== "POST") {
      return route.fulfill({ json: { chats: [], mcp_servers: ["google-gmail", "google-calendar"], mcp_opt_in: ["google-gmail"] } });
    }
    created.push(route.request().postDataJSON().mcp_disabled ?? null);
    return route.fulfill({ json: { chat: { ...existingChat, mcp_disabled: [] } } });
  });
  await page.route(`**/api/chats/${existingChat.id}/messages`, (route) => route.fulfill({ json: { messages: [] } }));
  await page.route(`**/api/chats/${existingChat.id}/mcp-consent`, (route) => route.fulfill({ json: { pending: null } }));
  const send = async () => {
    await page.getByRole("textbox", { name: "Message", exact: true }).fill("Hello");
    await page.getByRole("button", { name: "Send message" }).click();
  };
  await page.goto("/");
  const servers = page.getByRole("button", { name: "MCP 1/2" });
  await servers.click();
  await expect(page.getByRole("switch", { name: "google-gmail" })).not.toBeChecked();
  await page.getByRole("switch", { name: "google-gmail" }).check();
  await expect(page.getByRole("button", { name: "MCP 2/2" })).toBeVisible();
  await page.getByRole("button", { name: "Close MCP servers" }).click();
  await send();
  // An empty list, not a missing one, or the server would turn mail off again.
  await expect.poll(() => created).toEqual([[]]);

  await page.goto("/");
  await send();
  await expect.poll(() => created).toEqual([[], null]);
});
