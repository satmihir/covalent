import { expect, test as base, type Page, type Route } from "@playwright/test";
import type { Chat, Message } from "../../src/api";

export const chat: Chat = {
  id: "0123456789abcdef", title: "Confirmation browser coverage",
  created_at_ms: 1_800_000_000_000, updated_at_ms: 1_800_000_000_000,
  model: "test-model", effort: "medium", archived_at_ms: null, workspace: "browser-test",
};
export const PROMPT = "Would you like a shorter version of that explanation?";
export const WIDGET = "confirm-17";
export type Widget = {
  type: "confirmation" | "widget"; version: number; id: string; revision: number; prompt: string;
  spec?: { spoken: string; components: unknown[] };
  state: "pending" | "submitting" | "resolved" | "stale" | "unresolved";
  response: null | {
    request_id: string; value: "yes" | "no" | Record<string, string | string[]>; source: "button" | "text" | "voice";
    user_message_id: string | null; reply_message_id: string | null;
  };
  reason: string | null;
};
// Deliberately permit invalid wire metadata in fallback tests. The app must validate it.
export type WireMessage = Omit<Message, "widget"> & { widget?: unknown };
export const widget = (extra: Partial<Widget> = {}): Widget => ({
  type: "confirmation", version: 1, id: WIDGET, revision: 1, prompt: PROMPT,
  state: "pending", response: null, reason: null, ...extra,
});
export const message = (extra: Partial<WireMessage> = {}): WireMessage => ({
  id: "reply-17", chat_id: chat.id, role: "assistant", status: "complete",
  text: `${PROMPT}\n\nReply Yes or No.`, reason: null, created_at_ms: chat.created_at_ms,
  sources: [], images: [], activity: [], attachments: [], widget: widget(), ...extra,
});
export const answered = (value: "yes" | "no" = "yes", requestId = "answer-17", source: "button" | "text" = "button") => message({
  widget: widget({ state: "resolved", revision: 3, response: {
    request_id: requestId, value, source, user_message_id: requestId, reply_message_id: `reply:${requestId}`,
  } }),
});

export function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => { resolve = done; });
  return { promise, resolve };
}

type BrowserEvents = { emit: (event: unknown) => void; open: () => void; disconnect: () => void };
type TestWindow = Window & { confirmationEvents: BrowserEvents };
export const emit = (page: Page, event: unknown) => page.evaluate((value) => {
  (window as unknown as TestWindow).confirmationEvents.emit(value);
}, event);
export const connection = (page: Page, state: "open" | "disconnect") => page.evaluate((value) => {
  (window as unknown as TestWindow).confirmationEvents[value]();
}, state);

type Posted = { path: string; body: Record<string, unknown> };
export class ConfirmationFixture {
  chat = { ...chat };
  messages: WireMessage[] = [message()];
  posts: Posted[] = [];
  uploads: string[] = [];
  voice = false;
  snapshots = 0;
  /** Hold just the next GET, preserving its old bytes while an SSE update overtakes it. */
  nextSnapshot: { arrived: ReturnType<typeof deferred>; release: ReturnType<typeof deferred> } | null = null;
  response: ((route: Route, posted: Posted) => Promise<void>) | null = null;

  snapshot() { return { chat: this.chat, messages: this.messages, previews: {} }; }

  async admit(route: Route, posted: Posted) {
    const { request_id: requestId, value, text, confirmation_id: target } = posted.body;
    const clicked = posted.path.includes("/widgets/");
    const answer = clicked ? value : target ? String(text).replace(/[.!?]$/, "").toLowerCase() : null;
    const user = message({
      id: String(requestId), role: "user", widget: undefined,
      text: clicked ? (typeof value === "object" ? JSON.stringify(value) : value === "yes" ? "Yes" : "No") : String(text),
    });
    if (answer === "yes" || answer === "no" || (clicked && answer !== null && typeof answer === "object" && !Array.isArray(answer))) {
      this.messages = this.messages.map((row) => {
        const current = row.widget as Widget | undefined;
        if (!current || current.id !== (clicked ? decodeURIComponent(posted.path.split("/")[5]) : target)) return row;
        // Mirror admitted server rows, not just their widget receipt. Ordinary messages stay unmarked.
        user.confirmation_response = {
          widget_id: current.id, value: answer as NonNullable<Message["confirmation_response"]>["value"], source: clicked ? "button" : "text",
        };
        return { ...row, widget: { ...current, state: "resolved", revision: current!.revision + 2, response: {
          request_id: requestId, value: answer, source: clicked ? "button" : "text",
          user_message_id: requestId, reply_message_id: `reply:${requestId}`,
        } } };
      });
    } else {
      this.messages = this.messages.map((row) => {
        const current = row.widget as Widget | undefined;
        return current?.state === "pending" ? { ...row, widget: { ...current, state: "stale", revision: current.revision + 1, reason: "superseded" } } : row;
      });
    }
    // Use a completed continuation so the next ordinary user action is testable too.
    this.messages = [...this.messages, user, message({ id: `reply:${requestId}`, text: "Got it.", widget: undefined })];
    await route.fulfill({ json: { messages: this.messages, ...(clicked ? { response_request_id: requestId } : {}) } });
  }
}

export const test = base.extend<{ fixture: ConfirmationFixture }>({
  fixture: async ({ page }, use) => {
    const fixture = new ConfirmationFixture();
    const unexpected: string[] = [];
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    // Keep a controllable persistent EventSource rather than fulfilling a stream that
    // immediately closes. onopen is essential: a fresh GET must finish before taps enable.
    await page.addInitScript(() => {
      class FixtureSource extends EventTarget {
        static CONNECTING = 0; static OPEN = 1; static CLOSED = 2;
        readyState = 0;
        onopen: ((event: Event) => void) | null = null;
        onmessage: ((event: MessageEvent) => void) | null = null;
        onerror: ((event: Event) => void) | null = null;
        constructor(public url: string) {
          super();
          sources.push(this);
          setTimeout(() => { if (this.readyState !== 2) this.open(); }, 0);
        }
        open() { this.readyState = 1; this.onopen?.(new Event("open")); }
        close() { this.readyState = 2; }
      }
      const sources: FixtureSource[] = [];
      Object.defineProperty(window, "EventSource", { value: FixtureSource, configurable: true });
      (window as unknown as TestWindow).confirmationEvents = {
        emit(event) { for (const source of sources) if (source.readyState === 1) source.onmessage?.(new MessageEvent("message", { data: JSON.stringify(event) })); },
        open() { for (const source of sources) if (source.readyState !== 2) source.open(); },
        disconnect() { for (const source of sources) if (source.readyState !== 2) { source.readyState = 0; source.onerror?.(new Event("error")); } },
      };
    });
    await page.context().route("**/api/**", async (route) => {
      const request = route.request();
      const path = new URL(request.url()).pathname;
      const method = request.method();
      if (method === "GET" && path === `/api/chats/${chat.id}`) {
        fixture.snapshots++;
        const body = JSON.stringify(fixture.snapshot());
        const gate = fixture.nextSnapshot;
        fixture.nextSnapshot = null;
        if (gate) { gate.arrived.resolve(); await gate.release.promise; }
        await route.fulfill({ contentType: "application/json", body });
        return;
      }
      if (method === "POST" && (path === `/api/chats/${chat.id}/messages` || /^\/api\/chats\/[^/]+\/widgets\/[^/]+\/responses$/.test(path))) {
        const posted = { path, body: request.postDataJSON() as Record<string, unknown> };
        fixture.posts.push(posted);
        await (fixture.response ? fixture.response(route, posted) : fixture.admit(route, posted));
        return;
      }
      if (method === "PUT" && path.startsWith(`/api/chats/${chat.id}/files/`)) {
        fixture.uploads.push(path);
        await route.fulfill({ json: { path: "notes.txt", size: 5 } });
        return;
      }
      let body: unknown;
      if (method === "GET" && path === "/api/chats") body = { chats: [fixture.chat] };
      else if (method === "POST" && path === "/api/chats") body = { chat: fixture.chat };
      else if (method === "GET" && path === "/api/coding-status") body = { chats: {} };
      else if (method === "GET" && path === "/api/jobs") body = { jobs: [] };
      else if (method === "GET" && path === "/api/models") body = {
        models: [{ id: "test-model", provider: "test", family: "Test", version: "1", efforts: ["medium"], effort: "medium", note: "" }],
        default: "test-model", default_effort: "medium",
      };
      else if (method === "GET" && path === "/api/memory") body = { facts: [] };
      else if (method === "GET" && path === "/api/voice") body = { available: fixture.voice };
      else if (method === "GET" && path === "/api/personalization") body = { personalization: { instructions: "", nickname: "", occupation: "", about: "" } };
      else {
        unexpected.push(`${method} ${path}`);
        await route.fulfill({ status: 503, json: { error: "unmocked", message: "API request not allowed in browser tests" } });
        return;
      }
      await route.fulfill({ json: body });
    });
    await page.context().routeWebSocket(/\/api\//, (socket) => socket.close());
    await use(fixture);
    expect(unexpected, "Every API request must have an explicit local fixture").toEqual([]);
    expect(errors, "The browser should not have uncaught application errors").toEqual([]);
  },
});
export { expect };
// The native button group is named by its prompt; its associated status is a sibling.
export const group = (page: Page, prompt = PROMPT) => page.locator("section.confirmation").filter({
  has: page.getByRole("group", { name: prompt.replace(/\s+/g, " "), exact: true }),
});
export const composer = (page: Page) => page.getByRole("textbox", { name: "Message", exact: true });
export const openChat = (page: Page) => page.goto(`/c/${chat.id}`);

/** Sends a first message from the new-chat page or the open chat, then delivers `question`
 *  as its reply over the event stream, the way a reply arrives in a page that is open. */
export async function askLive(page: Page, fixture: ConfirmationFixture, from: "new" | "open", question: WireMessage) {
  fixture.messages = [];
  fixture.response = async (route, posted) => {
    if (fixture.posts.length > 1) return fixture.admit(route, posted);
    fixture.messages = [
      message({ id: String(posted.body.request_id), role: "user", text: String(posted.body.text), widget: undefined }),
      { ...question, text: "", status: "pending", widget: undefined },
    ];
    await route.fulfill({ json: { messages: fixture.messages } });
  };
  await page.goto(from === "new" ? "/" : `/c/${chat.id}`);
  await composer(page).fill("Ask me something.");
  await composer(page).press("Enter");
  await expect.poll(() => fixture.posts.length).toBe(1);
  fixture.messages = [fixture.messages[0], question];
  await emit(page, { type: "message", message: question });
}
