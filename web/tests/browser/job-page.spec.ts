import { CHAT, JOB, attempts, expect, job, question, sideways, test } from "../acceptance/fixture";

test("event wins over a slow snapshot and history refreshes", async ({ page, server }) => {
  server.jobs = [job()];
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  let first = true;
  server.on[`GET /api/jobs/${JOB}`] = async route => {
    if (first) { first = false; await held; return route.fulfill({ json: { job: job(), chat_title: "Chat", history: [] } }); }
    return route.fulfill({ json: { job: server.jobs[0], chat_title: "Chat", history: server.history } });
  };
  await page.goto(`/j/${JOB}`);
  await expect.poll(() => first).toBe(false);
  server.history = [{ at_ms: Date.now(), kind: "update", text: "Fresh history" }];
  await server.update({ doing: "Newer work" });
  await expect(page.getByText("Newer work")).toBeVisible();
  release();
  await expect(page.getByText("Fresh history")).toBeVisible();
  await expect(page.getByText("Newer work")).toBeVisible();
});

test("steering a finished job opens the new job without a reload", async ({ page, server }) => {
  const newId = "00000000000000b2";
  const next = job({ id: newId, title: "New work" });
  server.jobs = [job({ state: "finished", result: "Done", ended_at_ms: Date.now() }), next];
  server.on[`POST /api/chats/${CHAT}/jobs/${JOB}/messages`] = route => route.fulfill({ json: { job: next } });
  await page.goto(`/j/${JOB}`);
  await page.getByRole("textbox", { name: "Steer it, or ask why" }).fill("Do more");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page).toHaveURL(new RegExp(`/j/${newId}$`));
  await expect(page.getByRole("heading", { level: 1, name: "New work" })).toBeVisible();
  await page.goBack();
  await expect(page.getByRole("heading", { level: 1, name: "Faster memory lookup" })).toBeVisible();
});

test("long text stays inside the phone viewport and code is refreshed", async ({ page, server }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const long = "unbroken".repeat(80);
  server.jobs = [job({ title: long, question: question({ text: long }), charts: [attempts] })];
  let requests = 0;
  server.on[`GET /api/jobs/${JOB}/changes`] = route => { requests++; return route.fulfill({ json: { files: [{ path: long, added: 1, removed: 0, patch: `+${long}` }], more: true } }); };
  await page.goto(`/j/${JOB}`);
  await page.getByRole("button", { name: "Show code" }).click();
  await expect(page.getByText("More files are not shown.")).toBeVisible();
  expect(await sideways(page)).toBe(0);
  await page.getByRole("button", { name: "Hide code" }).click();
  await page.getByRole("button", { name: "Show code" }).click();
  await expect.poll(() => requests).toBe(2);
});


test("load and stop failures are visible and retryable", async ({ page, server }) => {
  server.jobs = [job()];
  let failed = false;
  server.on[`GET /api/jobs/${JOB}`] = route => failed
    ? route.fulfill({ json: { job: server.jobs[0], chat_title: null, history: [] } })
    : route.fulfill({ status: 503, json: { message: "Please try again." } });
  await page.goto(`/j/${JOB}`);
  await expect(page.getByRole("alert")).toContainText("Please try again.");
  failed = true;
  await page.getByRole("button", { name: "Retry" }).click();
  await expect(page.getByRole("heading", { name: "Faster memory lookup" })).toBeVisible();
  server.on[`POST /api/chats/${CHAT}/jobs/${JOB}/stop`] = route => route.fulfill({ status: 503, json: { message: "Could not stop." } });
  await page.getByRole("button", { name: "Stop", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("Could not stop.");
  await expect(page.getByRole("button", { name: "Stop", exact: true })).toBeEnabled();
});


test("stop and the current tab are at the top, steering stays reachable and keeps keyboard focus", async ({ page, server }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  server.jobs = [job({ charts: [attempts] }), job({ id: "00000000000000b2", title: "Other job", question: question() })];
  server.history = Array.from({ length: 10 }, (_, i) => ({ at_ms: Date.now() + i, kind: "update", text: `Step ${i}` }));
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  server.on[`POST /api/chats/${CHAT}/jobs/${JOB}/messages`] = async route => { await held; await route.fulfill({ json: { job: server.jobs[0] } }); };
  await page.goto(`/j/${JOB}`);
  const nav = page.getByRole("navigation", { name: "Work navigation" });
  await expect(nav.getByRole("link", { name: "Faster memory lookup" })).toHaveAttribute("aria-current", "page");
  const stop = page.getByRole("button", { name: "Stop", exact: true });
  const top = await stop.boundingBox();
  expect(top!.y).toBeLessThan(300);
  const field = page.getByRole("textbox", { name: "Steer it, or ask why" });
  await expect(field).toBeInViewport();
  await page.evaluate(() => window.scrollTo(0, document.body.scrollHeight));
  const last = page.getByText("Step 9");
  await expect(last).toBeInViewport();
  await expect(field).toBeInViewport();
  const lastBox = await last.boundingBox();
  const footerBox = await page.getByRole("complementary", { name: "Steer this work" }).boundingBox();
  expect(lastBox!.y + lastBox!.height).toBeLessThanOrEqual(footerBox!.y);
  await field.fill("Use less memory");
  await field.press("Enter");
  await expect(field).toBeFocused();
  await expect(field).toHaveAttribute("readonly", "");
  release();
  await expect(field).toHaveValue("");
  await expect(field).toBeFocused();
});

test("stopped and failed work uses human wording and ordinary updates have no visible label", async ({ page, server }) => {
  server.jobs = [job({ state: "stopped", ended_at_ms: Date.now(), git: { branch: "x", uncommitted_files: 2 } })];
  server.history = [{ at_ms: Date.now(), kind: "update", text: "Reading files" }];
  await page.goto(`/j/${JOB}`);
  await expect(page.getByText("You stopped it.", { exact: false })).toBeVisible();
  await expect(page.getByText("Branch x, 2 uncommitted files")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Result" })).toHaveCount(0);
  await expect(page.getByText("Update", { exact: true })).toHaveCSS("clip-path", "inset(50%)");
  await server.update({ state: "failed", note: "The build failed." });
  await expect(page.getByText("The build failed.")).toBeVisible();
  await expect(page.getByRole("heading", { name: "Result" })).toHaveCount(0);
});


test("finished results lead charts, with one quiet branch line and code before history", async ({ page, server }) => {
  server.jobs = [job({ state: "finished", ended_at_ms: Date.now(), result: "Faster by half.", evidence: "Measured twice.", note: "Done.", charts: [attempts], git: { branch: "agents", commits_ahead_of_default_branch: 0 } })];
  server.history = [{ at_ms: Date.now(), kind: "update", text: "History entry" }];
  await page.goto(`/j/${JOB}`);
  const result = page.getByRole("heading", { name: "Result" });
  const chart = page.locator(".jobpage-chart");
  await expect(result).toBeVisible();
  expect((await result.boundingBox())!.y).toBeLessThan((await chart.boundingBox())!.y);
  await expect(page.getByText("Branch agents, no commits")).toBeVisible();
  await expect(page.locator(".jobpage-outcome").getByText("Done.", { exact: true })).toHaveCount(0);
  expect((await page.getByRole("button", { name: "Show code" }).boundingBox())!.y).toBeLessThan((await page.getByRole("heading", { name: "History" }).boundingBox())!.y);
  await server.update({ note: "Tests are still running." });
  await expect(page.getByText("Tests are still running.")).toBeVisible();
});

test("tabs stay in one scrollable line with a visible current marker on wide and phone", async ({ page, server }) => {
  server.jobs = [job(), ...Array.from({ length: 7 }, (_, i) => job({ id: `other${i}`, title: `Another active job number ${i}` }))];
  await page.goto(`/j/${JOB}`);
  const nav = page.getByRole("navigation", { name: "Work navigation" });
  const current = nav.locator("[aria-current=page]");
  await expect(current).toHaveCSS("border-bottom-width", "2px");
  await expect(current).not.toHaveCSS("border-bottom-color", "rgba(0, 0, 0, 0)");
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 844 });
    await expect.poll(() => nav.evaluate(el => el.scrollHeight)).toBeLessThanOrEqual(56);
    expect(await nav.evaluate(el => el.scrollWidth > el.clientWidth)).toBe(true);
    expect(await sideways(page)).toBe(0);
    const box = await current.boundingBox();
    const bounds = await nav.boundingBox();
    expect(box!.x).toBeGreaterThanOrEqual(bounds!.x);
    expect(box!.x + box!.width).toBeLessThanOrEqual(bounds!.x + bounds!.width);
  }
});

test("long phone titles use smaller type and steering grows then shrinks", async ({ page, server }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  server.jobs = [job({ title: "A long request ".repeat(15) })];
  await page.goto(`/j/${JOB}`);
  await expect(page.getByRole("heading", { level: 1 })).toHaveCSS("font-size", "18px");
  const field = page.getByRole("textbox", { name: "Steer it, or ask why" });
  const initial = (await field.boundingBox())!.height;
  await expect(field).toHaveCSS("resize", "none");
  await field.fill("A longer instruction. ".repeat(40));
  await expect.poll(async () => (await field.boundingBox())!.height).toBeGreaterThan(initial);
  expect((await field.boundingBox())!.height).toBeLessThanOrEqual(160);
  await field.fill("Short");
  await expect.poll(async () => (await field.boundingBox())!.height).toBe(initial);
  expect(await sideways(page)).toBe(0);
});


test("too-long steering is kept, retried with the same id, and edited with a new id", async ({ page, server }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  server.jobs = [job()];
  const bodies: { text: string; request_id: string }[] = [];
  server.on[`POST /api/chats/${CHAT}/jobs/${JOB}/messages`] = route => {
    bodies.push(route.request().postDataJSON());
    if (bodies.length <= 3) return route.fulfill({ status: bodies.length === 2 ? 413 : 400, json: { error: "too_long", message: "The message is too long. The limit is 10000 bytes." } });
    return route.fulfill({ json: { job: server.jobs[0] } });
  };
  await page.goto(`/j/${JOB}`);
  const field = page.getByRole("textbox", { name: "Steer it, or ask why" });
  const send = page.getByRole("button", { name: "Send", exact: true });
  const text = "Keep these words. ".repeat(1500);
  await field.fill(text);
  expect(await field.evaluate(el => el.hasAttribute("maxlength"))).toBe(false);
  await send.click();
  await expect(page.getByRole("alert")).toHaveText("The message is too long. The limit is 10000 bytes.");
  await expect(field).toHaveValue(text);
  await send.click();
  await expect.poll(() => bodies.length).toBe(2);
  await expect(page.getByRole("alert")).toHaveText("The message is too long. The limit is 10000 bytes.");
  await expect(field).toHaveValue(text);
  expect(bodies[1]).toEqual(bodies[0]);
  // An edit that is undone still retries the identical instruction.
  await field.fill(`${text}x`);
  await field.fill(text);
  await send.click();
  await expect.poll(() => bodies.length).toBe(3);
  await expect(page.getByRole("alert")).toBeVisible();
  expect(bodies[2]).toEqual(bodies[0]);
  await field.fill("A shorter instruction");
  await send.click();
  await expect(field).toHaveValue("");
  expect(bodies[3].text).toBe("A shorter instruction");
  expect(bodies[3].request_id).not.toBe(bodies[0].request_id);
  expect(await sideways(page)).toBe(0);
});

for (const path of ["/work", `/j/${JOB}`]) {
  test(`written answers on ${path} preserve a server refusal and can be edited`, async ({ page, server }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    server.jobs = [job({ state: "waiting", question: question() })];
    let calls = 0;
    server.on[`POST /api/chats/${CHAT}/jobs/${JOB}/answer`] = route => {
      calls++;
      if (calls <= 2) return route.fulfill({ status: calls === 1 ? 400 : 413, json: { error: "too_long", message: "The answer is too long. The limit is 10000 bytes." } });
      const text = route.request().postDataJSON().text;
      return route.fulfill({ json: { job: job({ state: "waiting", question: question({ state: "answered", answer: text, answered_at_ms: Date.now() }) }) } });
    };
    await page.goto(path);
    const group = page.getByRole("group", { name: question().text });
    await group.getByRole("button", { name: "Something else" }).click();
    const field = group.getByRole("textbox", { name: "Your answer" });
    const send = group.getByRole("button", { name: "Send answer" });
    const text = "These words matter. ".repeat(1500);
    await field.fill(text);
    expect(await field.evaluate(el => el.scrollHeight > el.clientHeight)).toBe(true);
    expect((await field.boundingBox())!.height).toBeLessThanOrEqual(256);
    await send.click();
    await expect(group.getByRole("alert")).toHaveText("The answer is too long. The limit is 10000 bytes.");
    await expect(field).toHaveValue(text);
    await send.click();
    await expect.poll(() => calls).toBe(2);
    await expect(group.getByRole("alert")).toHaveText("The answer is too long. The limit is 10000 bytes.");
    await expect(field).toHaveValue(text);
    await field.fill("Shorter answer");
    await send.click();
    await expect(page.getByText("You said: Shorter answer")).toBeVisible();
    expect(server.calls.filter(call => call.path.endsWith("/answer")).map(call => call.body.text)).toEqual([text, text, "Shorter answer"]);
    expect(await sideways(page)).toBe(0);
  });
}


test("doing list marks remain legible beside long work on wide and phone", async ({ page, server }) => {
  server.jobs = [job({ items: [{ title: "Bugs", rows: [{ text: "A long unbroken item ".repeat(30), state: "doing", detail: null }] }] })];
  await page.goto(`/j/${JOB}`);
  const mark = page.locator(".jobpage-list-doing");
  await expect(page.getByRole("heading", { name: "Doing" })).toBeVisible();
  for (const width of [1280, 390]) {
    await page.setViewportSize({ width, height: 844 });
    await expect(mark).toHaveCSS("border-radius", "50%");
    await expect(mark).toHaveCSS("font-size", "0px");
    const bounds = await mark.boundingBox();
    expect(bounds?.width).toBe(12);
    expect(bounds?.height).toBe(12);
    expect(await sideways(page)).toBe(0);
  }
});
