import type { Page } from "@playwright/test";
import type { Job, Message, ServerEvent } from "../../src/api";
import { expect, existingChat, test } from "./fixtures";

const start = Date.now() - 4 * 60_000 - 5000;
const job = (over: Partial<Job>): Job => ({
  id: "job-1", chat_id: existingChat.id, message_id: "reply-1", session_id: "00112233aabbccdd", backend: "re:agent",
  name: "faster-start", repo: "me/edge-cache", title: "Find why cold starts are slow and fix it", state: "working",
  doing: null, done: null, total: null, action: null, result: null, evidence: null, note: null, git: null,
  notice_id: null, has_reply: false, started_at_ms: start, ended_at_ms: null, ...over,
});
const message = (id: string, role: Message["role"], text: string): Message => ({
  id, chat_id: existingChat.id, role, text, status: "complete", reason: null, created_at_ms: start,
  sources: [], images: [], activity: [], attachments: [],
});
const asked = [
  message("ask-1", "user", "Cold starts in edge-cache feel slow. Find out why and fix it."),
  message("reply-1", "assistant", "On it."),
];

/** open shows the chat with an event stream the test can write to. */
async function open(page: Page, messages: Message[], jobs: Job[]) {
  await page.addInitScript(() => {
    class Stream extends EventTarget {
      onopen: (() => void) | null = null;
      onmessage: ((e: MessageEvent) => void) | null = null;
      constructor() {
        super();
        (window as unknown as { emit: (data: string) => void }).emit = (data) => this.onmessage?.(new MessageEvent("message", { data }));
        setTimeout(() => this.onopen?.());
      }
      close() {}
    }
    window.EventSource = Stream as unknown as typeof EventSource;
  });
  await page.route(`**/api/chats/${existingChat.id}`, (route) => route.fulfill({ json: { chat: existingChat, messages, previews: {}, jobs } }));
  await page.goto(`/c/${existingChat.id}`);
}
const emit = (page: Page, event: ServerEvent) =>
  page.evaluate((data) => (window as unknown as { emit: (data: string) => void }).emit(data), JSON.stringify(event));

test("a card follows its job from start to ending without a reload", async ({ page }, info) => {
  await open(page, asked, [job({})]);
  const card = page.getByRole("article", { name: /cold starts/ });
  await expect(card).toContainText("Getting started");
  await expect(card).toContainText("Working, 4 min");
  await emit(page, { type: "job", job: job({ action: "Running cargo bench cold_start" }) });
  await expect(card.locator(".job-line")).toHaveText("Running cargo bench cold_start");
  await emit(page, { type: "job", job: job({ doing: "Timing starts from an empty disk", done: 3, total: 5, action: "Running cargo bench cold_start" }) });
  await expect(card).toContainText("3 of 5 done");
  await expect(card.getByRole("link", { name: "Watch live" })).toHaveAttribute("href", "/s/00112233aabbccdd");
  await page.screenshot({ path: info.outputPath("working.png") });

  await emit(page, { type: "job", job: job({ chat_id: "another", title: "Another chat's cold starts" }) });
  await emit(page, { type: "admitted", chat_id: existingChat.id, messages: [message("notice-1", "notice", "re:agent session faster-start reports: Done.")] });
  await emit(page, { type: "job", job: job({
    state: "finished", ended_at_ms: start + 12 * 60_000, result: "Cold starts take 1.0 s instead of 2.1 s.",
    evidence: "Five timed runs from an empty disk, before and after.", notice_id: "notice-1", has_reply: true,
    git: { branch: "faster-start", commits_ahead_of_default_branch: 2, uncommitted_files: 0, pushed: true, pull_request: { url: "https://github.com/me/edge-cache/pull/7", number: 7, state: "OPEN", title: "x" } },
  }) });
  await expect(page.getByRole("article")).toHaveCount(1);
  await expect(card).toContainText("Finished in 12 min");
  await expect(card).toContainText("Cold starts take 1.0 s instead of 2.1 s.");
  await expect(card).toContainText("2 commits, pushed");
  await expect(card.getByRole("link", { name: "Pull request 7" })).toBeVisible();
  await expect(card.getByRole("button", { name: "Stop" })).toHaveCount(0);
  // The card already says what the notice would.
  await expect(page.locator(".session-notice")).toHaveCount(0);
  await page.screenshot({ path: info.outputPath("finished.png") });

  await page.route("**/coding-replies/notice-1", (route) => route.fulfill({ json: { text: "The whole story." } }));
  await card.getByRole("button", { name: "Full reply" }).click();
  await expect(page.getByRole("dialog")).toContainText("The whole story.");
  await expect.poll(() => page.evaluate(() => localStorage.getItem("covalent.coding-reply-read.notice-1"))).toBe("1");
});

test("Stop acts on one click and a refusal can be tried again", async ({ page }) => {
  await open(page, asked, [job({})]);
  let calls = 0;
  await page.route("**/jobs/job-1/stop", (route) =>
    ++calls === 1 ? route.fulfill({ status: 409, json: { error: "not_stopped", message: "It could not be reached." } }) : route.fulfill({ json: {} }));
  const card = page.getByRole("article");
  await card.getByRole("button", { name: "Stop" }).click();
  await expect(card.getByRole("alert")).toHaveText("It could not be reached.");
  await card.getByRole("button", { name: "Stop" }).click();
  await expect(card.getByRole("button", { name: "Stopping…" })).toBeDisabled();
  await expect(card.getByRole("alert")).toHaveCount(0);
  await emit(page, { type: "job", job: job({ state: "stopped", ended_at_ms: start + 5 * 60_000 }) });
  await expect(card).toContainText("Stopped after 5 min");
  expect(calls).toBe(2);
});

test("once the chat moves on, a short line points back to the ended card", async ({ page }, info) => {
  const messages = [...asked, message("ask-2", "user", "Meanwhile, what is an LSM tree?"), message("reply-2", "assistant", "A way to store sorted data.\n\n".repeat(30)), message("notice-1", "notice", "re:agent session faster-start ended with failed: x")];
  await open(page, messages, [job({ state: "failed", ended_at_ms: start + 60_000, note: "ended with failed: the model was not available", notice_id: "notice-1" })]);
  await expect(page.locator(".session-notice")).toContainText("Find why cold starts are slow and fix it: failed");
  await page.locator(".session-notice").getByRole("button", { name: "Show" }).click();
  await expect(page.getByRole("article")).toBeInViewport();
  await page.screenshot({ path: info.outputPath("failed.png") });
});
