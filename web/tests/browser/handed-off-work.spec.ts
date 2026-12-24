import { asked, CHAT, expect, job, JOB, minutes, question, START, test } from "./job-fixtures";

const other = (n: number, over = {}) => job({ id: `00000000000000b${n}`, title: `Other job ${n}`, ...over });

test("what needs the owner comes first and is answered in place", async ({ page, server }) => {
  server.jobs = [job({ state: "waiting", question: question() }), other(1, { question: question({ id: "q2", text: "Keep the old name?" }) }),
    other(2, { left: minutes(20, 25) }), other(3, { state: "finished", ended_at_ms: START + 60_000, result: "Reminders fire once." })];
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
  await server.update({ id: "00000000000000b1", state: "stopped", ended_at_ms: Date.now(), question: question({ id: "q2", text: "Keep the old name?", state: "withdrawn" }) });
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
