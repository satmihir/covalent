import { answerPath, asked, attempts, card, CHAT, expect, job, JOB, minutes, question, test } from "./job-fixtures";

test("one click answers, once, and the card says what was chosen", async ({ page, server }) => {
  server.jobs = [job()];
  await page.goto(`/c/${CHAT}`);
  await expect(card(page)).toContainText("Trying idea 4");
  await expect(asked(card(page))).toHaveCount(0);
  await server.update({ question: question() });
  await expect(card(page)).toContainText("Needs you");
  const group = asked(card(page));
  await expect(group.getByRole("button", { name: /Merge at 148 ms/ })).toContainText("Uses 300 MB more memory");
  let reply!: () => void;
  const held = new Promise<void>((done) => (reply = done));
  const answered = question({ state: "answered", answer: "Merge at 148 ms", answered_at_ms: Date.now() });
  server.on[`POST ${answerPath}`] = async (route) => { await held; await route.fulfill({ json: { job: job({ question: answered }) } }); };
  await group.getByRole("button", { name: /Merge at 148 ms/ }).click();
  await expect(group.getByRole("button", { name: /Merge at 240 ms/ })).toBeDisabled();
  await expect(group.getByRole("button", { name: /Merge at 148 ms/ })).toBeDisabled();
  reply();
  await server.update({ question: answered });
  await expect(card(page)).toContainText("You chose Merge at 148 ms");
  await expect(card(page)).not.toContainText("Needs you");
  const calls = server.calls.filter((c) => c.path === answerPath);
  expect(calls.map((c) => c.body)).toEqual([{ question_id: "q1", option: 0 }]);
});

test("own words, and a refusal that can be tried again", async ({ page, server }) => {
  server.jobs = [job({ state: "waiting", question: question() })];
  await page.goto(`/c/${CHAT}`);
  await expect(card(page)).toContainText("Needs you");
  const group = asked(card(page));
  server.on[`POST ${answerPath}`] = (route) => route.fulfill({ status: 503, json: { error: "unreachable", message: "The session could not be reached." } });
  await group.getByRole("button", { name: /Merge at 240 ms/ }).click();
  await expect(card(page).getByRole("alert")).toContainText("The session could not be reached.");
  await expect(group.getByRole("button", { name: /Merge at 240 ms/ })).toBeEnabled();
  const answered = question({ state: "answered", answer: "Look at the disk", answered_at_ms: Date.now() });
  server.on[`POST ${answerPath}`] = (route) => route.fulfill({ json: { job: job({ question: answered }) } });
  await group.getByRole("button", { name: "Something else" }).click();
  await card(page).getByRole("textbox", { name: "Your answer" }).fill("Look at the disk");
  await card(page).getByRole("button", { name: "Send answer" }).click();
  await expect.poll(() => server.calls.filter((c) => c.path === answerPath).at(-1)?.body).toEqual({ question_id: "q1", text: "Look at the disk" });
  await server.update({ state: "working", question: answered });
  await expect(card(page)).toContainText("You said: Look at the disk");
});

test("time left is a range that counts down, or no guess", async ({ page, server }) => {
  await page.clock.install({ time: Date.now() });
  server.jobs = [job({ done: 3, total: 5, left: minutes(10.4, 14.2) })];
  await page.goto(`/c/${CHAT}`);
  await expect(card(page)).toContainText("About 10 to 15 min left");
  await expect(card(page)).toContainText("3 of 5 done");
  await page.clock.runFor(4 * 60_000);
  await expect(card(page)).toContainText("About 6 to 11 min left");
  await page.clock.runFor(12 * 60_000);
  await expect(card(page)).toContainText("Taking longer than expected");
  const now = await page.evaluate(() => Date.now());
  await server.update({ left: { low_ms: 5 * 60_000, high_ms: 5 * 60_000, at_ms: now, slipped: false } });
  await expect(card(page)).toContainText("About 5 min left");
  await expect(card(page)).not.toContainText("Taking longer");
  await server.update({ left: { low_ms: 20_000, high_ms: 50_000, at_ms: now, slipped: false } });
  await expect(card(page)).toContainText("Under a minute left");
  await server.update({ left: null });
  await expect(card(page)).toContainText("3 of 5 done");
  await expect(card(page)).not.toContainText(/min left|minute left|Too early/);
  await server.update({ done: null, total: null });
  await expect(card(page)).toContainText("Too early to guess");
});

test("the card has the first chart, small, and leads to the job's page", async ({ page, server }) => {
  server.jobs = [job({ charts: [attempts] })];
  server.history = [{ at_ms: Date.now(), kind: "started", text: "Faster memory lookup" }];
  await page.goto(`/c/${CHAT}`);
  const chart = card(page).getByRole("img", { name: /Lookup time/ });
  await expect(chart).toBeVisible();
  expect((await chart.boundingBox())!.height).toBeLessThan(200);
  await expect(card(page).getByRole("table")).toHaveCount(0);
  await expect(card(page).getByRole("link", { name: "See the work" })).toHaveAttribute("href", `/j/${JOB}`);
  await card(page).getByRole("link", { name: "See the work" }).click();
  await expect(page).toHaveURL(new RegExp(`/j/${JOB}$`));
  await expect(page.getByRole("heading", { level: 1, name: "Faster memory lookup" })).toBeVisible();
});
