import { test as base, expect, type Locator, type Page, type Route } from "@playwright/test";

// Every shape here is written out in the goal. The types are loose on purpose: a check must not depend
// on what the page calls its own types.
export type Any = Record<string, any>;

export const CHAT = "0123456789abcdef";
export const JOB = "00000000000000a1";
const NOW = Date.now();
export const START = NOW - 4 * 60_000 - 5_000;

export const job = (over: Any = {}): Any => ({
  id: JOB, chat_id: CHAT, chat_title: "Memory lookups", message_id: "reply-1", session_id: "00112233aabbccdd", backend: "re:agent",
  name: "faster-lookup", repo: "me/memory", title: "Faster memory lookup", state: "working",
  doing: "Trying idea 4", done: null, total: null, action: null, result: null, evidence: null, note: null, git: null,
  notice_id: null, has_reply: false, started_at_ms: START, ended_at_ms: null,
  question: null, left: null, charts: [], items: [], ...over,
});
export const question = (over: Any = {}): Any => ({
  id: "q1", text: "Is the extra speed worth 300 MB of memory?", state: "open", answer: null,
  options: [{ label: "Merge at 148 ms", cost: "Uses 300 MB more memory" }, { label: "Merge at 240 ms", cost: "Same memory, misses the goal" }],
  asked_at_ms: START + 60_000, answered_at_ms: null, ...over,
});
export const attempts: Any = {
  title: "Lookup time", kind: "attempts", unit: "ms", goal: 200, points: [
    { label: "Where it started", value: 420, outcome: "kept", note: null },
    { label: "Smaller index pages", value: 318, outcome: "dropped", note: "No faster" },
    { label: "Read pages in parallel", value: 240, outcome: "kept", note: null },
    { label: "Keep the index in memory", value: 148, outcome: "open", note: "Needs 300 MB" },
  ],
};
export const compare: Any = {
  title: "Tasks solved", kind: "compare", unit: null, goal: null,
  points: [{ label: "Current", value: 13, outcome: null, note: null }, { label: "Asks first", value: 16, outcome: null, note: null }],
};
export const items: Any = { title: "Bugs", rows: [
  { text: "Upload hangs when the line drops", state: "stuck", detail: "Cut the connection halfway" },
  { text: "Draft lost on reload", state: "doing", detail: null }, { text: "Reminder fires twice", state: "done", detail: null }] };

const message = (id: string, role: string, text: string) => ({
  id, chat_id: CHAT, role, text, status: "complete", reason: null, created_at_ms: START, sources: [], images: [], activity: [], attachments: [],
});

/** Server is the state the fixture's API answers from; `on` takes over one route, "POST /api/…". */
export type Server = {
  jobs: Any[]; history: Any[]; changes: Any; push: Any; calls: { method: string; path: string; body: any }[];
  on: Record<string, (route: Route) => Promise<void> | void>;
  emit: (event: Any) => Promise<void>;
  /** update changes a job, for later requests and as an event. */
  update: (over: Any) => Promise<void>;
};

export const test = base.extend<{ server: Server }>({
  server: async ({ page }, use) => {
    const chat = { id: CHAT, title: "Memory lookups", created_at_ms: START, updated_at_ms: START, model: "test-model", effort: "medium", archived_at_ms: null, workspace: "x" };
    const emit = (event: Any) => page.evaluate((data) => (window as any).emit(data), JSON.stringify(event));
    const server: Server = {
      jobs: [], history: [], changes: { files: [], more: false }, calls: [], on: {}, emit,
      push: { key: "BDd3_hVL9fZi9Ybo2UUzA284WG5FZR30_95YeZJsiApwXKpNcF1rRPF3foIiBHXRdJI2Qhumhf6_LFTeZaNndIo", prefs: { question: true, ended: true, late: true } },
      update: async (over) => {
        const id = over.id ?? server.jobs[0].id;
        server.jobs = server.jobs.map((j) => (j.id === id ? { ...j, ...over } : j));
        await emit({ type: "job", job: server.jobs.find((j) => j.id === id) });
      },
    };
    await page.addInitScript(() => {
      const open = new Set<any>();
      (window as any).emit = (data: string) => open.forEach((s) => {
        const event = new MessageEvent("message", { data });
        s.onmessage?.(event);
        s.dispatchEvent(event);
      });
      class Stream extends EventTarget {
        onopen: any = null; onmessage: any = null; onerror: any = null; readyState = 1;
        constructor() { super(); open.add(this); setTimeout(() => { this.onopen?.(new Event("open")); this.dispatchEvent(new Event("open")); }); }
        close() { open.delete(this); this.readyState = 2; }
      }
      (window as any).EventSource = Stream;
    });
    await page.context().route("**/api/**", async (route) => {
      const request = route.request();
      const path = new URL(request.url()).pathname, method = request.method(), key = `${method} ${path}`;
      let body: any = null;
      try { body = request.postDataJSON(); } catch { /* no JSON */ }
      if (method !== "GET") server.calls.push({ method, path, body });
      if (server.on[key]) return server.on[key](route);
      const one = server.jobs.find((j) => path === `/api/jobs/${j.id}`);
      const answers: Any = {
        "GET /api/chats": { chats: [chat] },
        [`GET /api/chats/${CHAT}`]: { chat, previews: {}, jobs: server.jobs, messages: [message("ask-1", "user", "Make it faster. Under 200 ms."), message("reply-1", "assistant", "On it.")] },
        "GET /api/coding-status": { chats: {} },
        "GET /api/models": { models: [{ id: "test-model", provider: "test", family: "Test", version: "1", efforts: ["medium"], effort: "medium", note: "" }], default: "test-model", default_effort: "medium" },
        "GET /api/voice": { available: false },
        "GET /api/connections": { google: { configured: false, state: "disconnected", email: null, services: [], redirect: "" } },
        "GET /api/personalization": { personalization: { instructions: "", nickname: "", occupation: "", about: "" } },
        [`GET /api/chats/${CHAT}/files`]: { files: [], more: false },
        "GET /api/jobs": { jobs: server.jobs },
        "GET /api/push": server.push,
        [`GET /api/jobs/${one?.id}/changes`]: server.changes,
      };
      if (one && method === "GET") return route.fulfill({ json: { job: one, chat_title: "Memory lookups", history: server.history } });
      if (/^GET \/api\/jobs\/[^/]+\/changes$/.test(key)) return route.fulfill({ json: server.changes });
      if (key === "PUT /api/push/prefs") {
        server.push = { ...server.push, prefs: { ...server.push.prefs, ...body } };
        return route.fulfill({ json: server.push });
      }
      if (answers[key]) return route.fulfill({ json: answers[key] });
      return route.fulfill({ status: 404, json: { error: "not_found", message: "There is no such thing here." } });
    });
    await page.context().routeWebSocket(/\/api\//, (socket) => socket.close());
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await use(server);
    expect(errors, "the page threw").toEqual([]);
  },
});
export { expect };

export const card = (page: Page): Locator => page.getByRole("article", { name: /Faster memory lookup/ });
export const asked = (within: Page | Locator): Locator => within.getByRole("group", { name: "Is the extra speed worth 300 MB of memory?" });
export const answerPath = `/api/chats/${CHAT}/jobs/${JOB}/answer`;
export const minutes = (low: number, high: number, over: Any = {}) => ({ low_ms: low * 60_000, high_ms: high * 60_000, at_ms: Date.now(), slipped: false, ...over });
/** sideways is how far the page can be scrolled to the side. */
export const sideways = (page: Page) => page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
