import { answerPath, asked, attempts, CHAT, compare, expect, items, job, JOB, minutes, question, START, test } from "./job-fixtures";

const history = [
  { at_ms: START, kind: "started", text: "Faster memory lookup" }, { at_ms: START + 60_000, kind: "update", text: "Measuring where it starts" },
  { at_ms: START + 90_000, kind: "message", text: "Look at the disk instead" }];

test("a job's page shows the whole job and follows it", async ({ page, server }) => {
  server.jobs = [job({ charts: [attempts, compare], items: [items], done: 3, total: 5, left: minutes(10, 15) })];
  server.history = history;
  await page.goto(`/j/${JOB}`);
  const main = page.getByRole("main");
  await expect(page.getByRole("heading", { level: 1, name: "Faster memory lookup" })).toBeVisible();
  await expect(main).toContainText(/About (9 to 15|10 to 15) min left/);
  for (const name of [/Lookup time/, /Tasks solved/]) await expect(main.getByRole("img", { name })).toBeVisible();
  await expect(main).toContainText("Goal");
  const table = main.getByRole("table", { name: /Lookup time/ });
  await expect(table.getByRole("row", { name: /Smaller index pages.*318/ })).toHaveCount(1);
  await expect(table).toContainText(/dropped/i);
  await expect(main).toContainText("Upload hangs when the line drops");
  await expect(main.getByRole("heading", { name: "History" })).toBeVisible();
  await expect(main).toContainText("Measuring where it starts");
  await expect(page.getByRole("link", { name: "All work" })).toHaveAttribute("href", "/work");
  await server.update({ doing: "Reading pages in parallel", question: question() });
  await expect(main).toContainText("Reading pages in parallel");
  await expect(main).toContainText("Needs you");
  server.on[`POST ${answerPath}`] = (route) => route.fulfill({ json: { job: server.jobs[0] } });
  await asked(page).getByRole("button", { name: /Merge at 240 ms/ }).click();
  await expect.poll(() => server.calls.find((c) => c.path === answerPath)?.body).toEqual({ question_id: "q1", option: 1 });
});

test("steering sends once, keeps words that failed, and goes on to the new job", async ({ page, server }) => {
  server.jobs = [job()];
  await page.goto(`/j/${JOB}`);
  const path = `/api/chats/${CHAT}/jobs/${JOB}/messages`;
  const field = page.getByRole("textbox", { name: "Steer it, or ask why" });
  server.on[`POST ${path}`] = (route) => route.fulfill({ status: 503, json: { error: "unreachable", message: "It could not be reached." } });
  await field.fill("Use less memory");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("It could not be reached.");
  await expect(field).toHaveValue("Use less memory");
  server.on[`POST ${path}`] = (route) => route.fulfill({ json: { job: server.jobs[0] } });
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(field).toHaveValue("");
  const sent = server.calls.filter((c) => c.path === path).map((c) => c.body);
  expect(sent.map((b) => b.text)).toEqual(["Use less memory", "Use less memory"]);
  expect(sent[0].request_id).toBe(sent[1].request_id);
});

test("the code is fetched when asked for, as plain text", async ({ page, server }) => {
  server.jobs = [job({ state: "finished", ended_at_ms: START + 60_000, result: "148 ms, down from 420." })];
  server.changes = { more: false, files: [
    { path: "src/index.ts", added: 1, removed: 1, patch: "@@ -1 +1 @@\n-const ix = await load()\n+const ix = cached ??= <b>load</b>()" },
    { path: "logo.png", added: 0, removed: 0, patch: null }] };
  let asked = 0;
  server.on[`GET /api/jobs/${JOB}/changes`] = (route) => { asked++; return route.fulfill({ json: server.changes }); };
  await page.goto(`/j/${JOB}`);
  await expect(page.getByRole("main")).toContainText("148 ms, down from 420.");
  expect(asked).toBe(0);
  await page.getByRole("button", { name: "Show code" }).click();
  await expect(page.getByText("src/index.ts")).toBeVisible();
  await expect(page.getByText("cached ??= <b>load</b>()")).toBeVisible();
  await expect(page.getByText("logo.png")).toBeVisible();
  await page.getByRole("button", { name: "Hide code" }).click();
  await expect(page.getByText("src/index.ts")).toBeHidden();
});

test("Stop works from here, and an unknown job says so", async ({ page, server }) => {
  server.jobs = [job()];
  server.on[`POST /api/chats/${CHAT}/jobs/${JOB}/stop`] = (route) => route.fulfill({ json: {} });
  await page.goto(`/j/${JOB}`);
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect.poll(() => server.calls.some((c) => c.path.endsWith("/stop"))).toBe(true);
  await server.update({ state: "stopped", ended_at_ms: Date.now() });
  await expect(page.getByRole("main")).toContainText(/Stopped/);
  await expect(page.getByRole("button", { name: "Stop", exact: true })).toHaveCount(0);
  await page.goto("/j/00000000000000ff");
  await expect(page.getByRole("link", { name: "All work" })).toBeVisible();
  await expect(page.locator("body")).toContainText(/no such|not found|no job|there is no/i);
});
