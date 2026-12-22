import { test, expect, existingChat } from "./fixtures";

const aliases = ["home", "notes"];
const disclosureText = "MCP servers: home, notes. Registered reads, including snapshots, can run without approval. Other calls require approval. The Covalent server privately caches image previews. The model provider may receive untrusted tool metadata and results, including previews, now and in later turns.";

test("a new chat discloses MCP discovery before the first typed send", async ({ page }) => {
  let release!: () => void;
  const bootstrap = new Promise<void>((resolve) => { release = resolve; });
  await page.route("**/api/chats", async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    await bootstrap;
    await route.fulfill({ json: { chats: [], mcp_servers: aliases } });
  });

  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  const send = page.getByRole("button", { name: "Send message" });
  try {
    await page.goto("/");
    await draft.fill("Hello");
    await expect(send).toBeDisabled();
    await draft.press("Enter");
    await expect(draft).toHaveValue("Hello");
  } finally {
    release();
  }

  const disclosure = page.getByRole("note");
  await expect(disclosure).toBeVisible();
  await expect(disclosure).toHaveText(disclosureText);
  await expect(disclosure.getByRole("button")).toHaveCount(0);
  await expect(draft).toHaveAccessibleDescription(disclosureText);
  await expect(send).toBeEnabled();
});

test.describe("native bridge simulation", () => {
  test.use({ nativeBridge: true });

  test("failed bootstrap blocks sending and voice mode until resync succeeds", async ({ page }) => {
    let recovered = false;
    await page.route("**/api/chats", (route) => {
      if (route.request().method() !== "GET") return route.fallback();
      return recovered
        ? route.fulfill({ json: { chats: [existingChat], mcp_servers: aliases } })
        : route.abort();
    });
    await page.route("**/api/voice", (route) => route.fulfill({ json: { available: true } }));
    await page.route(`**/api/chats/${existingChat.id}/mcp-consent`, (route) => route.fulfill({ json: { pending: null } }));

    await page.goto(`/c/${existingChat.id}`);
    await expect(page.getByRole("alert")).toBeVisible();
    const voice = page.getByRole("button", { name: "Start voice mode" });
    const draft = page.getByRole("textbox", { name: "Message", exact: true });
    await expect(voice).toBeDisabled();
    await draft.fill("Hello");
    await expect(page.getByRole("button", { name: "Send message" })).toBeDisabled();
    await draft.clear();

    recovered = true;
    await page.evaluate(() => document.dispatchEvent(new Event("visibilitychange")));
    const disclosure = page.getByRole("note");
    await expect(disclosure).toHaveText(disclosureText);
    await voice.click();
    await expect(page.locator(".voice-native")).toBeVisible();
    await expect(disclosure).toBeVisible();
  });
});

test("disclosure is shown on an existing chat but not on an archived chat", async ({ page }) => {
  const archived = { ...existingChat, id: "1111111111111111", archived_at_ms: existingChat.updated_at_ms };
  await page.route("**/api/chats", (route) => route.fulfill({ json: { chats: [existingChat], mcp_servers: aliases } }));
  await page.route("**/api/chats/*/mcp-consent", (route) => route.fulfill({ json: { pending: null } }));
  await page.route(`**/api/chats/${archived.id}`, (route) => route.fulfill({ json: { chat: archived, messages: [], previews: {} } }));

  const disclosure = page.getByRole("note");
  await page.goto(`/c/${existingChat.id}`);
  await expect(disclosure).toHaveText(disclosureText);
  await page.goto(`/c/${archived.id}`);
  await expect(page.getByText("This chat is archived.", { exact: false })).toBeVisible();
  await expect(disclosure).toHaveCount(0);
});

for (const mcp_servers of [[], undefined]) {
  test(`no disclosure with ${mcp_servers ? "an empty" : "an absent"} server list`, async ({ page }) => {
    await page.route("**/api/chats", (route) => route.fulfill({ json: { chats: [], mcp_servers } }));
    await page.goto("/");
    await page.getByRole("textbox", { name: "Message", exact: true }).fill("Hello");
    await expect(page.getByRole("button", { name: "Send message" })).toBeEnabled();
    await expect(page.getByRole("note")).toHaveCount(0);
  });
}
