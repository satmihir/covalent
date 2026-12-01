import { test as base, expect, type Page, type TestInfo } from "@playwright/test";
import type { Chat, Message, Personalization } from "../../src/api";

export const existingChat: Chat = {
  id: "0123456789abcdef",
  title: "Sidebar browser coverage",
  created_at_ms: 1_800_000_000_000,
  updated_at_ms: 1_800_000_000_000,
  model: "test-model",
  effort: "medium",
  archived_at_ms: null,
  workspace: "browser-test",
};

const messages: Message[] = [{
  id: "fedcba9876543210",
  chat_id: existingChat.id,
  role: "assistant",
  text: "This conversation stays visible when the sidebar is collapsed.",
  status: "complete",
  reason: null,
  created_at_ms: existingChat.created_at_ms,
  sources: [], images: [], activity: [], attachments: [],
}];

type Options = { emptyChats: boolean; nativeBridge: boolean };

export const test = base.extend<Options>({
  emptyChats: [false, { option: true }],
  nativeBridge: [false, { option: true }],
  page: async ({ page, emptyChats, nativeBridge }, use) => {
    if (nativeBridge) {
      await page.addInitScript(() => {
        Object.defineProperty(window, "webkit", {
          value: { messageHandlers: { covalent: { postMessage() {} } } },
        });
      });
    }

    const unexpected: string[] = [];
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    let personalization: Personalization = { instructions: "", nickname: "", occupation: "", about: "" };
    // Catch every API method before navigation: no request may reach Vite's live API proxy.
    await page.context().route("**/api/**", async (route) => {
      const request = route.request();
      const path = new URL(request.url()).pathname;
      const method = request.method();
      if (method === "GET" && path === "/api/events") {
        await route.fulfill({ contentType: "text/event-stream", body: "retry: 600000\n: browser fixture\n\n" });
        return;
      }
      let body: unknown;
      if (method === "GET" && path === "/api/chats") body = { chats: emptyChats ? [] : [existingChat] };
      else if (method === "GET" && path === `/api/chats/${existingChat.id}`) body = { chat: existingChat, messages, previews: {} };
      else if (method === "GET" && path === "/api/coding-status") body = { chats: {} };
      else if (method === "GET" && path === "/api/models") body = {
        models: [{ id: "test-model", provider: "test", family: "Test", version: "1", efforts: ["medium"], effort: "medium", note: "" }],
        default: "test-model", default_effort: "medium",
      };
      else if (method === "GET" && path === "/api/voice") body = { available: false };
      else if (method === "GET" && path === "/api/personalization") body = { personalization };
      else if (method === "PUT" && path === "/api/personalization") {
        personalization = request.postDataJSON();
        body = { personalization };
      } else if (method === "GET" && path === `/api/chats/${existingChat.id}/files`) body = {
        files: [{ path: "example.txt", size: 21, modified_at_ms: existingChat.updated_at_ms }], more: false,
      };
      else if (method === "GET" && path === `/api/chats/${existingChat.id}/files/example.txt`) {
        await route.fulfill({ contentType: "text/plain", body: "Browser fixture file.\n" });
        return;
      } else {
        unexpected.push(`${method} ${path}`);
        await route.fulfill({ status: 503, json: { error: "unmocked", message: "API request not allowed in browser tests" } });
        return;
      }
      await route.fulfill({ json: body });
    });
    // The product uses SSE; block future API WebSockets too, without blocking Vite HMR.
    await page.context().routeWebSocket(/\/api\//, (socket) => socket.close());
    await use(page);
    expect(unexpected, "Every API request must have an explicit local fixture").toEqual([]);
    expect(errors, "The browser should not have uncaught application errors").toEqual([]);
  },
});

export { expect };

export async function expectMainWidth(page: Page, width: number) {
  await expect.poll(() => page.locator("main").evaluate((el) => el.getBoundingClientRect().width)).toBeCloseTo(width, 0);
}

export async function expectPhoneDrawerClosed(page: Page) {
  await expect.poll(() => page.locator(".sidebar").evaluate((el) => el.getBoundingClientRect().right)).toBeLessThanOrEqual(0);
  await expect(page.locator(".scrim")).not.toBeVisible();
}

/** Save real browser geometry and a matching screenshot for manual review, even on success. */
export async function captureLayoutEvidence(page: Page, testInfo: TestInfo, state: string) {
  const geometry = await page.evaluate(() => {
    const main = document.querySelector("main")!.getBoundingClientRect();
    const sidebar = document.querySelector("#chat-sidebar")!.getBoundingClientRect();
    const files = document.querySelector(".files")?.getBoundingClientRect();
    return {
      viewportWidth: innerWidth,
      mainWidth: main.width,
      mainLeft: main.left,
      sidebarWidth: sidebar.width,
      filesWidth: files?.width ?? 0,
    };
  });
  const screenshot = testInfo.outputPath(`laptop-${state}.png`);
  await page.screenshot({ path: screenshot, fullPage: true, animations: "disabled" });
  console.log(`[${testInfo.project.name}] ${state}: ${JSON.stringify(geometry)} screenshot=${screenshot}`);
  await testInfo.attach(`${state}-geometry`, { body: JSON.stringify(geometry, null, 2), contentType: "application/json" });
  await testInfo.attach(`${state}-screenshot`, { path: screenshot, contentType: "image/png" });
}
