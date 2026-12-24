import { expect, test, type Page, type Route } from "@playwright/test";
import type { Action, Chat, Message, SessionView } from "../../src/api";

const SESSION = "0123456789abcdef";

const chat: Chat = {
  id: "fedcba9876543210",
  title: "Coding chat",
  created_at_ms: 1_800_000_000_000,
  updated_at_ms: 1_800_000_000_000,
  model: "test-model",
  effort: "medium",
  archived_at_ms: null,
  workspace: "browser-test",
};

const action = (call_id: string, target: string, session?: string): Action => ({
  call_id, tool: "session_start", target, state: "done", operation: null, error: null, ...(session ? { session } : {}),
});

const OTHER = "00000000000000aa";

const reply = (id: string, text: string, activity: Action[]): Message => ({
  id,
  chat_id: chat.id,
  role: "assistant",
  text,
  status: "complete",
  reason: null,
  created_at_ms: chat.created_at_ms,
  sources: [], images: [], attachments: [],
  activity,
});

// The first reply has one re:agent session row that carries its ID, one Claude Code row and
// one row stored before rows carried IDs: only the first links to a live view. The second has
// only the other two kinds; the third reached two re:agent sessions.
const messages: Message[] = [
  reply("0000000000000001", "Started.", [action("a", "fix-it", SESSION), action("b", "claude-task"), action("c", "older-task")]),
  reply("0000000000000002", "Nothing to watch.", [action("d", "claude-only"), action("e", "older-only")]),
  reply("0000000000000003", "Sent to both.", [action("f", "fix-it", SESSION), action("g", "other-fix", OTHER)]),
];

/** Activity is the folded activity line of the reply that says `text`. */
const activity = (page: Page, text: string) =>
  page.locator(".row").filter({ hasText: text }).locator(".activity");

const approval = {
  approval_id: "approval-1",
  run: { session: { session_id: SESSION, instance_id: "instance-1" }, run_id: "run-1" },
  deadline_at_ms: Date.now() + 290_000,
};

const consent = {
  approval_id: "approval-1",
  path: "/home/me/elsewhere/project",
  missing: false,
  plan: false,
  read_only: false,
  deadline_at_ms: approval.deadline_at_ms,
  approval,
};

const view = (extra: Partial<SessionView> = {}): SessionView => ({
  seq: 3,
  session_id: SESSION,
  name: "fix-it",
  repo: "me/proj",
  model: "gpt-6.1-sol",
  effort: "high",
  live: true,
  state: "working",
  rows: [
    { key: "e0", role: "user", text: "Fix the flaky test", action: null },
    { key: "ca", role: "tool", text: "", action: { call_id: "a", tool: "read_file", target: "src/lib.rs", state: "done", operation: null, error: null } },
    { key: "e2", role: "assistant", text: "I need **one more folder**.", action: null },
  ],
  run: { run_id: "run-1", activity: "workspace_consent" },
  preview: "",
  approvals: { available: true, reason: null },
  consent: null,
  resolved: null,
  ...extra,
});

const stream = (...events: object[]) =>
  `retry: 200\n\n${events.map((e) => `data: ${JSON.stringify(e)}\n\n`).join("")}`;
const snapshot = (v: SessionView) => ({ type: "snapshot", seq: v.seq, view: v });

type Fixture = {
  /** events answers each successive connection to the session's event stream. */
  events: ((route: Route) => Promise<void>)[];
  decide?: (route: Route) => Promise<void>;
};

/** Mock answers every API request from local fixtures; anything else fails the test, so no
 *  request reaches Vite's proxy to a real Covalent. */
async function mock(page: Page, fixture: Fixture = { events: [] }) {
  const unexpected: string[] = [];
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  let connections = 0;
  await page.context().route("**/api/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname;
    const method = request.method();
    if (method === "GET" && path === "/api/events") {
      await route.fulfill({ contentType: "text/event-stream", body: "retry: 600000\n: browser fixture\n\n" });
      return;
    }
    if (method === "GET" && path === `/api/coding-sessions/${SESSION}/events`) {
      const answer = fixture.events[Math.min(connections++, fixture.events.length - 1)];
      await answer(route);
      return;
    }
    if (method === "POST" && path === `/api/coding-sessions/${SESSION}/approvals/approval-1` && fixture.decide) {
      await fixture.decide(route);
      return;
    }
    let body: unknown;
    if (method === "GET" && path === "/api/chats") body = { chats: [chat] };
    else if (method === "GET" && path === `/api/chats/${chat.id}`) body = { chat, messages, previews: {} };
    else if (method === "GET" && path === "/api/coding-status") body = { chats: {} };
    else if (method === "GET" && path === "/api/jobs") body = { jobs: [] };
    else if (method === "GET" && path === "/api/models") body = {
      models: [{ id: "test-model", provider: "test", family: "Test", version: "1", efforts: ["medium"], effort: "medium", note: "" }],
      default: "test-model", default_effort: "medium",
    };
    else if (method === "GET" && path === "/api/memory") body = { facts: [] };
    else if (method === "GET" && path === "/api/voice") body = { available: false };
    else if (method === "GET" && path === "/api/personalization") body = { personalization: { instructions: "", nickname: "", occupation: "", about: "" } };
    else {
      unexpected.push(`${method} ${path}`);
      await route.fulfill({ status: 503, json: { error: "unmocked", message: "API request not allowed in browser tests" } });
      return;
    }
    await route.fulfill({ json: body });
  });
  await page.context().routeWebSocket(/\/api\//, (socket) => socket.close());
  return () => {
    expect(unexpected, "Every API request must have an explicit local fixture").toEqual([]);
    expect(errors, "The browser should not have uncaught application errors").toEqual([]);
  };
}

const sse = (body: string) => (route: Route) => route.fulfill({ contentType: "text/event-stream", body });

test("a finished reply shows a live view link for each re:agent session without expanding", async ({ page }, testInfo) => {
  const done = await mock(page);
  await page.goto(`/c/${chat.id}`);
  const first = activity(page, "Started.");
  await expect(first.getByRole("button", { name: "3 actions" })).toHaveAttribute("aria-expanded", "false");
  const link = first.getByRole("link", { name: "Open live session view" });
  await expect(link).toBeVisible();
  await expect(link).toHaveAttribute("href", `/s/${SESSION}`);
  await expect(link).toHaveAttribute("target", "_blank");
  await expect(activity(page, "Nothing to watch.").getByRole("link")).toHaveCount(0);
  const both = activity(page, "Sent to both.");
  await expect(both.getByRole("link")).toHaveCount(2);
  await expect(both.getByRole("link", { name: "Open live session view for fix-it" })).toHaveAttribute("href", `/s/${SESSION}`);
  await expect(both.getByRole("link", { name: "Open live session view for other-fix" })).toHaveAttribute("href", `/s/${OTHER}`);
  await page.screenshot({ path: testInfo.outputPath("thread-folded-links.png") });

  // Expanded, the link moves to the session's own row and the other rows have none.
  await first.getByRole("button", { name: "3 actions" }).click();
  await expect(first.getByRole("link")).toHaveCount(1);
  await expect(first.locator(".action").filter({ hasText: "fix-it" }).getByRole("link", { name: "Open live session view" })).toBeVisible();
  await expect(first.locator(".action").filter({ hasText: "claude-task" }).getByRole("link")).toHaveCount(0);
  await expect(first.locator(".action").filter({ hasText: "older-task" }).getByRole("link")).toHaveCount(0);
  done();
});

test("the iPhone app shows no live view link", async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, "webkit", { value: { messageHandlers: { covalent: { postMessage() {} } } } });
  });
  const done = await mock(page);
  await page.goto(`/c/${chat.id}`);
  await expect(page.getByText("Sent to both.")).toBeVisible();
  await expect(page.locator("a.session-link")).toHaveCount(0);
  await activity(page, "Started.").getByRole("button", { name: "3 actions" }).click();
  await expect(page.getByText("Started session fix-it")).toBeVisible();
  await expect(page.locator("a.session-link")).toHaveCount(0);
  done();
});

test("a session that cannot be viewed says so", async ({ page }) => {
  const done = await mock(page, {
    events: [(route) => route.fulfill({ status: 404, json: { error: "not_found", message: "no" } })],
  });
  await page.goto(`/s/${SESSION}`);
  await expect(page.getByRole("heading", { name: "No live view for this session" })).toBeVisible();
  done();
});

test("a stopped session shows its history and says a message starts it", async ({ page }, testInfo) => {
  const idle = view({ live: false, state: "waiting", run: null, approvals: { available: false, reason: "The session is not running. A message starts it again." } });
  const done = await mock(page, { events: [sse(stream(snapshot(idle)))] });
  await page.goto(`/s/${SESSION}`);
  await expect(page.getByRole("heading", { name: "fix-it" })).toBeVisible();
  await expect(page.getByText("me/proj · gpt-6.1-sol high")).toBeVisible();
  await expect(page.locator(".session-state")).toHaveText("Not running");
  await expect(page.getByText("The session is not running. Its history is below")).toBeVisible();
  await expect(page.getByText("Fix the flaky test")).toBeVisible();
  await expect(page.locator(".markdown strong")).toHaveText("one more folder");
  await expect(page.getByPlaceholder("Message the session to start it again")).toBeVisible();
  await expect(page.getByRole("button", { name: "Allow" })).toHaveCount(0);
  await page.screenshot({ path: testInfo.outputPath("session-not-running.png"), fullPage: true });
  done();
});

test("an answer waits for the session to confirm it before showing the outcome", async ({ page }, testInfo) => {
  let decided: () => void = () => {};
  const answered = new Promise<void>((resolve) => (decided = resolve));
  let posted: unknown = null;
  const pending = view({ consent });
  const allowed = view({ seq: 9, run: { run_id: "run-1", activity: "tool" }, resolved: { approval_id: "approval-1", state: "allowed" } });
  const done = await mock(page, {
    events: [
      sse(stream(snapshot(pending))),
      // The next connection is answered only once the decision has been posted, with the
      // outcome re:agent reported.
      async (route) => {
        await answered;
        await route.fulfill({ contentType: "text/event-stream", body: stream(snapshot(allowed)) });
      },
    ],
    decide: async (route) => {
      posted = route.request().postDataJSON();
      await route.fulfill({ json: { request_id: "r" } });
      decided();
    },
  });
  await page.goto(`/s/${SESSION}`);
  const prompt = page.getByRole("region", { name: "The agent asks to work in another folder" });
  await expect(prompt.getByText(consent.path)).toBeVisible();
  await expect(prompt.getByText("This folder exists.")).toBeVisible();
  await expect(prompt.getByText(/\d+ min left/)).toBeVisible();
  await expect(page.locator(".session-state")).toHaveText("Needs your answer");
  await page.screenshot({ path: testInfo.outputPath("session-consent.png"), fullPage: true });
  await prompt.getByRole("button", { name: "Allow" }).click();
  await expect(page.getByText(/^Allowed\. The agent checks the folder again/)).toBeVisible();
  expect(posted).toMatchObject({ decision: "allow", approval });
  await expect(prompt).toHaveCount(0);
  done();
});

test("a refused answer is reported as not applied, and the request stays", async ({ page }) => {
  const done = await mock(page, {
    events: [sse(stream(snapshot(view({ consent }))))],
    decide: (route) => route.fulfill({ status: 409, json: { error: "conflict", message: "workspace approval was already decided" } }),
  });
  await page.goto(`/s/${SESSION}`);
  await page.getByRole("button", { name: "Deny" }).click();
  await expect(page.getByRole("alert")).toHaveText(/^Not applied: the request was already answered/);
  await expect(page.getByText(/^Denied/)).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Allow" })).toBeEnabled();
  done();
});

test("outcomes from elsewhere and unavailable approvals are stated plainly", async ({ page }, testInfo) => {
  const elsewhere = view({ run: null, state: "idle", resolved: { approval_id: "approval-1", state: "denied" } });
  const done = await mock(page, { events: [sse(stream(snapshot(elsewhere)))] });
  await page.goto(`/s/${SESSION}`);
  await expect(page.getByText("Denied in another view.")).toBeVisible();
  done();

  const older = view({
    consent,
    approvals: { available: false, reason: "This session's process was started by an older Covalent and cannot take approvals. They work once it restarts." },
  });
  const page2 = await page.context().newPage();
  await page.context().unrouteAll({ behavior: "ignoreErrors" });
  const done2 = await mock(page2, { events: [sse(stream(snapshot(older)))] });
  await page2.goto(`/s/${SESSION}`);
  await expect(page2.getByText(/can't answer workspace requests\. This session's process was started by an older Covalent/)).toBeVisible();
  await expect(page2.getByRole("button", { name: "Allow" })).toHaveCount(0);
  await page2.screenshot({ path: testInfo.outputPath("session-approvals-unavailable.png"), fullPage: true });
  done2();
});

test("timed out requests say so", async ({ page }) => {
  const done = await mock(page, { events: [sse(stream(snapshot(view({ run: null, state: "idle", resolved: { approval_id: "approval-1", state: "timed_out" } }))))] });
  await page.goto(`/s/${SESSION}`);
  await expect(page.getByText("The request timed out before anyone answered.")).toBeVisible();
  done();
});
