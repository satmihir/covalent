import type { Page, Route } from "@playwright/test";
import type { Message } from "../../src/api";
import { existingChat as chat, expect, test } from "./fixtures";

const chatPath = `/c/${chat.id}`;
const apiPath = `/api/chats/${chat.id}`;
const replyId = "mcp-reply";
const args = `{"precise":9007199254740993,"line":"one\\ntwo","marker":"\u202e","markup":"<img src=invalid> happ${"y".repeat(2500)}end"}`;
const reply: Message = {
  id: replyId, chat_id: chat.id, role: "assistant", text: "", status: "pending", reason: null,
  created_at_ms: chat.created_at_ms, sources: [], images: [], activity: [], attachments: [],
};
const user: Message = { ...reply, id: "mcp-prompt", role: "user", status: "complete", text: "Look up the fixture." };
const review = (id = "approval-one", deadline = Date.now() + 120_000) => ({
  approval: { approval_id: id, run: { session: { session_id: chat.id, instance_id: "opening-one" }, run_id: replyId }, deadline_at_ms: deadline },
  call_id: `call-${id}`, server: "home", endpoint: "https://mcp.home.arpa/mcp",
  auth_mode: "anonymous", tool: "lookup", revision: "rev-1", arguments_json: args,
});

type FixtureWindow = Window & { mcpEvent?: (value: unknown) => void; nativeCalls: unknown[] };

async function fixture(page: Page, initial: ReturnType<typeof review> | null = review()) {
  const state = { review: initial, messages: [user, reply], posts: [] as Record<string, unknown>[],
    onDecision: null as ((route: Route, body: Record<string, unknown>) => Promise<void>) | null };
  await page.addInitScript(() => {
    class FixtureSource {
      onopen?: () => void;
      onmessage?: (event: MessageEvent<string>) => void;
      constructor() {
        (window as FixtureWindow).mcpEvent = (value) => this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(value) }));
        setTimeout(() => this.onopen?.(), 0);
      }
      close() { delete (window as FixtureWindow).mcpEvent; }
    }
    Object.defineProperty(window, "EventSource", { value: FixtureSource });
  });
  await page.route("**/api/chats", (route) => route.fulfill({ json: { chats: [chat], mcp_servers: ["home"] } }));
  await page.route(`**${apiPath}`, (route) => route.fulfill({ json: { chat, messages: state.messages, previews: {} } }));
  await page.route(`**${apiPath}/mcp-consent`, async (route) => {
    if (route.request().method() === "GET") return route.fulfill({ json: { pending: state.review } });
    const body = route.request().postDataJSON() as Record<string, unknown>;
    state.posts.push(body);
    if (state.onDecision) return state.onDecision(route, body);
    state.review = null;
    await route.fulfill({ json: { receipt: body } });
  });
  return state;
}

async function hint(page: Page, pending: boolean) {
  await page.evaluate(({ id, pending }) => (window as FixtureWindow).mcpEvent?.({ type: "mcp_consent", chat_id: id, pending }), { id: chat.id, pending });
}
const allow = (page: Page) => page.getByRole("button", { name: "Allow once", exact: true });
const deny = (page: Page) => page.getByRole("button", { name: "Deny", exact: true });

test("reviews complete literal arguments and each identical call needs its own decision", async ({ page }) => {
  const state = await fixture(page);
  const first = state.review!;
  await page.goto(chatPath);
  await expect(allow(page)).toBeEnabled();
  await expect(deny(page)).toBeFocused();
  const reviewArgs = page.locator("pre").filter({ hasText: "9007199254740993" });
  await expect(reviewArgs).toContainText("\\u202e", { ignoreCase: true });
  await expect(reviewArgs).toContainText("<img src=invalid>");
  await expect(reviewArgs).toContainText("yyyyend");
  await expect(reviewArgs.locator("img")).toHaveCount(0);
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  await draft.fill("yes");
  await draft.press("Enter");
  expect(state.posts).toEqual([]);
  await expect(draft).toHaveValue("yes");

  await allow(page).click();
  await expect(allow(page)).toHaveCount(0);
  expect(state.posts).toEqual([{ request_id: expect.any(String), approval: first.approval, decision: "allow_once" }]);

  const second = review("approval-two");
  state.review = second;
  await hint(page, true);
  await expect(deny(page)).toBeEnabled();
  await deny(page).click();
  await expect(deny(page)).toHaveCount(0);
  expect(state.posts[1]).toEqual({ request_id: expect.any(String), approval: second.approval, decision: "deny" });
  expect(state.posts[1].request_id).not.toBe(state.posts[0].request_id);
});

test("pending reply reconciles a missed hint and clears when the Run finishes", async ({ page }) => {
  const state = await fixture(page, null);
  await page.goto(chatPath);
  await expect(allow(page)).toHaveCount(0);
  state.review = review("missed-hint");
  await expect(allow(page)).toBeEnabled({ timeout: 10_000 });
  const completed: Message = { ...reply, status: "complete", text: "Back on the same run." };
  state.messages = [user, completed];
  await page.evaluate((message) => (window as FixtureWindow).mcpEvent?.({ type: "message", message }), completed);
  await expect(page.getByText(completed.text, { exact: true })).toBeVisible();
  await expect(allow(page)).toHaveCount(0);
  expect(state.posts).toEqual([]);
});

test("a lost decision response retries only the same receipt request", async ({ page }) => {
  const state = await fixture(page);
  state.onDecision = async (route, body) => {
    if (state.posts.length === 1) return route.abort();
    state.review = null;
    await route.fulfill({ json: { receipt: body } });
  };
  await page.goto(chatPath);
  await allow(page).click();
  await page.getByRole("button", { name: /retry.*decision/i }).click();
  await expect(allow(page)).toHaveCount(0);
  expect(state.posts).toHaveLength(2);
  expect(state.posts[1]).toEqual(state.posts[0]);
});

test("expiry never dispatches, and uncertain cancellation stays visible after reload", async ({ page }) => {
  const state = await fixture(page, review("short", Date.now() + 120_000));
  await page.clock.install();
  await page.goto(chatPath);
  await expect(allow(page)).toBeEnabled();
  await page.clock.fastForward(121_000);
  await expect(allow(page)).toHaveCount(0);
  expect(state.posts).toEqual([]);
  state.review = null;
  state.messages = [user, { ...reply, status: "cancelled", mcp_effect_unknown: true }];
  await page.reload();
  await expect(page.getByText("The server may have acted. Check it before trying again.", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Retry", exact: true })).toHaveCount(0);
});

test.describe("native voice bridge", () => {
  test.use({ nativeBridge: true });
  test("pending review stops voice without cancelling the Run", async ({ page }) => {
    const state = await fixture(page, null);
    state.messages = [];
    await page.route("**/api/voice", (route) => route.fulfill({ json: { available: true } }));
    await page.goto(chatPath);
    await page.evaluate(() => {
      const w = window as FixtureWindow;
      w.nativeCalls = [];
      Reflect.get(w, "webkit").messageHandlers.covalent.postMessage = (value: unknown) => w.nativeCalls.push(value);
    });
    await page.getByRole("button", { name: "Start voice mode" }).click();
    await expect(page.locator(".voice-native")).toBeVisible();
    state.review = review();
    state.messages = [user, reply];
    await page.evaluate(({ id, messages }) => (window as FixtureWindow).mcpEvent?.({ type: "admitted", chat_id: id, messages }), { id: chat.id, messages: state.messages });
    await hint(page, true);
    await expect(allow(page)).toBeVisible();
    await expect(page.locator(".voice-native")).toHaveCount(0);
    const nativeCalls = await page.evaluate(() => (window as FixtureWindow).nativeCalls);
    expect(nativeCalls).toEqual([{ voice: chat.id }, { voice: null }]);
    expect(state.posts).toEqual([]);
  });
});

test("MCP server events update only the matching chat without a resync", async ({ page }) => {
  const state = await fixture(page, null);
  state.messages = [];
  await page.goto(chatPath);
  const button = page.getByRole("button", { name: /^MCP/ });
  await expect(button).toHaveText("MCP 1/1");
  const emit = (chat_id: string, mcp_disabled: string[]) => page.evaluate((event) =>
    (window as FixtureWindow).mcpEvent?.(event), { type: "mcp_servers", chat_id, mcp_disabled });
  await emit(chat.id, ["home"]);
  await expect(button).toHaveText("MCP 0/1");
  await emit("1111111111111111", []);
  await button.click();
  const home = page.getByRole("switch", { name: "home" });
  await expect(home).not.toBeChecked();
  await emit(chat.id, []);
  await expect(home).toBeChecked();
});
