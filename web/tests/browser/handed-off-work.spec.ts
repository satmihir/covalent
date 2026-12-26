import { asked, CHAT, expect, job, JOB, minutes, question, START, test } from "./job-fixtures";

const other = (n: number, over = {}) => job({ id: `00000000000000b${n}`, title: `Other job ${n}`, ...over });

test("what needs the owner comes first and is answered in place", async ({ page, server }) => {
  server.jobs = [job({ state: "waiting", question: question() }), other(1, { question: question({ id: "q2", text: "Keep the old name?" }) }),
    other(2, { left: minutes(20, 25) }), other(3, { state: "finished", ended_at_ms: START + 60_000, closed_at_ms: START + 60_000, result: "Reminders fire once." })];
  await page.goto("/work");
  await expect(page.getByRole("heading", { level: 1, name: "Two things need you" })).toBeVisible();
  const running = page.getByRole("region", { name: "Running now" }), done = page.getByRole("region", { name: "Done" });
  await expect(running).toContainText("Other job 2");
  await expect(running).toContainText(/min left/);
  await expect(done).toContainText("Reminders fire once.");
  await expect(done).not.toContainText("Other job 2");
  await expect(done.getByRole("link", { name: /Other job 3/ })).toHaveAttribute("href", "/j/00000000000000b3");
  await expect(page.getByRole("link", { name: /^Work/ })).toContainText("2");
  const path = `/api/chats/${CHAT}/jobs/${JOB}/answer`;
  const answered = question({ state: "answered", answer: "Merge at 148 ms", answered_at_ms: Date.now() });
  server.on[`POST ${path}`] = (route) => route.fulfill({ json: { job: job({ question: answered }) } });
  await asked(page).getByRole("button", { name: /Merge at 148 ms/ }).click();
  await server.update({ state: "working", question: answered });
  await expect(page.getByRole("heading", { level: 1, name: "One thing needs you" })).toBeVisible();
  await expect(running).toContainText("Faster memory lookup");
  await server.update({ id: "00000000000000b1", state: "stopped", ended_at_ms: Date.now(), closed_at_ms: Date.now(), question: question({ id: "q2", text: "Keep the old name?", state: "withdrawn" }) });
  await expect(page.getByRole("heading", { level: 1, name: "Nothing needs you" })).toBeVisible();
  await expect(done).toContainText("Other job 1");
  expect(server.calls.filter((c) => c.path === path).length).toBe(1);
});

test("a job that starts elsewhere appears, and an empty page is not a dead end", async ({ page, server }) => {
  await page.goto("/work");
  await expect(page.getByRole("heading", { level: 1, name: "Nothing needs you" })).toBeVisible();
  server.jobs = [job()];
  await server.emit({ type: "job", job: server.jobs[0] });
  await expect(page.getByRole("region", { name: "Running now" })).toContainText("Faster memory lookup");
  await page.getByRole("link", { name: "Chat", exact: true }).click();
  await expect(page).toHaveURL(/\/(c\/[0-9a-f]+)?$/);
  await expect(page.getByRole("link", { name: /^Work/ })).toBeVisible();
});

test("the chat page counts what needs the owner in any chat", async ({ page, server }) => {
  server.jobs = [job({ question: question() }), other(1, { chat_id: "fedcba9876543210", question: question({ id: "q2" }) })];
  await page.goto("/");
  await expect(page.getByRole("link", { name: /^Work/ })).toContainText("2");
  await page.getByRole("link", { name: /^Work/ }).click();
  await expect(page).toHaveURL(/\/work$/);
  await expect(page.getByRole("heading", { level: 1, name: "Two things need you" })).toBeVisible();
});

const pull = (over = {}) => ({ url: "https://github.com/me/memory/pull/12", number: 12, state: "OPEN", status: "ready", passed: 4, running: 0, failing: [], head: "abc123", base: "main", ...over });
const ended = { state: "finished", ended_at_ms: START + 60_000, closed_at_ms: null, result: "Opened it." };

test("a ready pull request waits for the owner and is merged on a second click", async ({ page, server }, info) => {
  server.jobs = [job({ ...ended, pull: pull() }), other(1, { doing: "Reading the logs" }), other(2, { ...ended, pull: pull({ number: 13, status: "running", passed: 1, running: 3 }) })];
  await page.goto("/work");
  await expect(page.getByRole("heading", { level: 1, name: "One thing needs you" })).toBeVisible();
  await expect(page.getByRole("link", { name: /^Work/ })).toContainText("1");
  await expect(page.getByRole("region", { name: "Still open" })).toContainText("Checks running, 1 of 4 done");
  const card = page.getByRole("article", { name: /Faster memory lookup/ });
  await expect(card.getByRole("link", { name: "Chat: Memory lookups" })).toHaveAttribute("href", `/c/${CHAT}`);
  const path = `/api/chats/${CHAT}/jobs/${JOB}/merge`;
  await card.getByRole("button", { name: "Merge", exact: true }).click();
  await expect(card).toContainText("Merge pull request 12 into main?");
  expect(server.calls.filter((c) => c.path === path)).toEqual([]);
  await page.screenshot({ path: info.outputPath("work.png") });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({ path: info.outputPath("work-phone.png") });
  expect(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth)).toBe(true);
  // A push in between is another commit, so it is asked about again.
  await server.update({ pull: pull({ head: "def456" }) });
  await expect(card).not.toContainText("into main?");
  await card.getByRole("button", { name: "Merge", exact: true }).click();
  server.on[`POST ${path}`] = (route) => route.fulfill({ status: 409, json: { error: "not_merged", message: "The pull request is not ready to merge any more." } });
  await card.getByRole("button", { name: "Yes, merge" }).click();
  await expect(card.getByRole("alert")).toContainText("not ready to merge any more");
  server.on[`POST ${path}`] = (route) => route.fulfill({ json: { job: server.jobs[0] } });
  await card.getByRole("button", { name: "Merge", exact: true }).click();
  await card.getByRole("button", { name: "Yes, merge" }).click();
  await expect.poll(() => server.calls.filter((c) => c.path === path).map((c) => c.body)).toEqual([{ head: "def456" }, { head: "def456" }]);
  await server.update({ closed_at_ms: Date.now(), pull: pull({ state: "MERGED", status: "merged" }) });
  await expect(page.getByRole("heading", { level: 1, name: "Nothing needs you" })).toBeVisible();
  await expect(page.getByRole("region", { name: "Done" })).toContainText("Pull request 12: Merged");
});

test("work is steered from the overview, and a session at work offers no merge", async ({ page, server }) => {
  server.jobs = [job({ pull: pull() })];
  await page.goto("/work");
  const card = page.getByRole("article");
  await expect(card.locator(".job-pull")).toContainText("ready to merge");
  await expect(card.getByRole("button", { name: "Merge", exact: true })).toHaveCount(0);
  const path = `/api/chats/${CHAT}/jobs/${JOB}/messages`;
  server.on[`POST ${path}`] = (route) => route.fulfill({ json: { job: server.jobs[0] } });
  await card.getByRole("button", { name: "Steer" }).click();
  await card.getByRole("textbox", { name: "Steer it, or ask why" }).fill("Leave the config alone");
  await card.getByRole("button", { name: "Send", exact: true }).click();
  await expect(card).toContainText("Passed on.");
  expect(server.calls.find((c) => c.path === path)?.body.text).toBe("Leave the config alone");
});

test("finished work is short until asked for", async ({ page, server }) => {
  server.jobs = Array.from({ length: 9 }, (_, n) => other(n, { ...ended, closed_at_ms: START + n }));
  await page.goto("/work");
  const done = page.getByRole("region", { name: "Done" });
  await expect(done.getByRole("link")).toHaveCount(6);
  await expect(done.getByRole("link").first()).toHaveText("Other job 8");
  await done.getByRole("button", { name: "Show all 9" }).click();
  await expect(done.getByRole("link")).toHaveCount(9);
});
