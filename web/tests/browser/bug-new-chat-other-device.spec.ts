import { test, expect, existingChat } from "./fixtures";

test("a chat first used on another device appears in the live sidebar", async ({ page }) => {
  // Keep an event stream open and let this page observe a second device's admission.
  await page.addInitScript(() => {
    const sources: { readyState: number; onmessage: ((event: MessageEvent) => void) | null }[] = [];
    class FakeSource {
      readyState = 0;
      onopen: ((event: Event) => void) | null = null;
      onmessage: ((event: MessageEvent) => void) | null = null;
      onerror: ((event: Event) => void) | null = null;
      constructor() { sources.push(this); setTimeout(() => { this.readyState = 1; this.onopen?.(new Event("open")); }, 0); }
      close() { this.readyState = 2; }
    }
    Object.defineProperty(window, "EventSource", { value: FakeSource });
    (window as unknown as { emitChatEvent: (value: unknown) => void }).emitChatEvent = (value) => {
      for (const source of sources) if (source.readyState === 1) source.onmessage?.(new MessageEvent("message", { data: JSON.stringify(value) }));
    };
  });
  const remote = { ...existingChat, id: "1111111111111111", title: null, updated_at_ms: existingChat.updated_at_ms + 1 };
  let chats = [existingChat];
  let hold = false;
  let arrived!: () => void;
  let release!: () => void;
  let finished!: () => void;
  const heldRequest = new Promise<void>((resolve) => { arrived = resolve; });
  const heldResponse = new Promise<void>((resolve) => { release = resolve; });
  const finishedResponse = new Promise<void>((resolve) => { finished = resolve; });
  await page.route("**/api/chats", async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const snapshot = chats;
    if (hold) {
      hold = false;
      arrived();
      await heldResponse;
      await route.fulfill({ json: { chats: snapshot } });
      finished();
      return;
    }
    await route.fulfill({ json: { chats: snapshot } });
  });
  await page.route("**/api/coding-status", (route) => route.fulfill({ json: {
    chats: { [remote.id]: { active: true, reply_ids: [] } },
  } }));
  await page.goto("/");
  await expect(page.getByRole("link", { name: existingChat.title! })).toBeVisible();
  chats = [remote, existingChat];
  hold = true;
  const emit = (value: unknown) => page.evaluate((event) =>
    (window as unknown as { emitChatEvent: (value: unknown) => void }).emitChatEvent(event), value);
  await emit({ type: "admitted", chat_id: remote.id, messages: [{ id: "message", chat_id: remote.id, role: "user", text: "Hello", status: "complete", reason: null, created_at_ms: Date.now(), sources: [], images: [], activity: [], attachments: [] }] });
  // The first snapshot contains the new chat but not its title yet.
  await Promise.race([heldRequest, new Promise((_, reject) => setTimeout(() => reject(new Error("unknown chat did not trigger a list refresh")), 3000))]);
  chats = [{ ...remote, title: "Violet pelicans" }, existingChat];
  await emit({ type: "title", chat_id: remote.id, title: "Violet pelicans" });
  await expect(page.getByRole("link", { name: "Violet pelicans: Coding in progress" })).toBeVisible();
  release();
  await finishedResponse;
  // A slower old snapshot must not replace the title or reorder the new chat.
  await expect(page.locator(".chat-row").first().locator("a")).toHaveAttribute("href", `/c/${remote.id}`);
  await expect(page.getByRole("link", { name: "Violet pelicans: Coding in progress" })).toBeVisible();
});
