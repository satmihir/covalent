import { JOB, attempts, compare, expect, items, job, question, sideways, test } from "../acceptance/fixture";

test("job charts and lists fit at desktop and phone sizes", async ({ page, server }, info) => {
  server.jobs = [job({ question: question(), done: 3, total: 5, charts: [attempts, compare], items: [items] })];
  await page.goto(`/j/${JOB}`);
  await expect(page.getByRole("img", { name: /Lookup time/ })).toBeVisible();
  const table = page.getByRole("table", { name: /Lookup time/ });
  await expect(table).toContainText("318");
  await expect(table.getByText("Where it started", { exact: true })).toHaveCount(1);
  await page.screenshot({ path: info.outputPath("job-wide.png"), fullPage: true });
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.getByRole("img", { name: /Tasks solved/ })).toBeVisible();
  expect(await sideways(page)).toBe(0);
  await page.screenshot({ path: info.outputPath("job-phone.png"), fullPage: true });
  await page.emulateMedia({ colorScheme: "dark" });
  await page.screenshot({ path: info.outputPath("job-phone-dark.png"), fullPage: true });
});


test("large charts and lists, and quiet and ended states, stay usable", async ({ page, server }) => {
  test.setTimeout(60_000);
  const points = Array.from({ length: 40 }, (_, i) => ({ label: `Idea ${i + 1}`, value: 400 - i * 5, outcome: i % 2 ? "dropped" : "kept", note: null }));
  const rows = Array.from({ length: 60 }, (_, i) => ({ text: `Issue ${i + 1}`, state: ["todo", "doing", "done", "stuck"][i % 4], detail: null }));
  const scenes = [
    { name: "attempts", data: job({ question: question(), charts: [{ ...attempts, points }] }) },
    { name: "compare", data: job({ charts: [compare] }) },
    { name: "list", data: job({ items: [{ title: "Issues", rows }] }) },
    { name: "empty", data: job({ doing: null, action: null }) },
    ...["failed", "stopped", "lost"].map(state => ({ name: state, data: job({ state, ended_at_ms: Date.now(), note: "The session ended.", git: { branch: "work", uncommitted_files: 1 } }) })),
  ];
  for (const scene of scenes) {
    server.jobs = [scene.data];
    for (const dark of [false, true]) {
      await page.emulateMedia({ colorScheme: dark ? "dark" : "light" });
      for (const width of [1280, 390]) {
        await page.setViewportSize({ width, height: 860 });
        await page.goto(`/j/${JOB}`);
        await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
        expect(await sideways(page), `${scene.name} ${width}`).toBe(0);
      }
    }
  }
});


test("attempt axes have round ticks, room for points, and readable large values", async ({ page, server }) => {
  const chart = { ...attempts, goal: null, points: [
    { label: "Start", value: 1_000_000_000, outcome: "kept", note: null },
    { label: "New", value: 2_000_000_000, outcome: "kept", note: null },
  ] };
  server.jobs = [job({ charts: [chart] })];
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/j/${JOB}`);
  const svg = page.getByRole("img", { name: /Lookup time/ });
  await expect(svg).toBeVisible();
  const labels = svg.locator('text.chart-axis[text-anchor="end"]');
  await expect(labels).toHaveText(["0", "1B", "2B"]);
  expect(await labels.evaluateAll(nodes => nodes.every(node => (node as SVGGraphicsElement).getBBox().x >= 0))).toBe(true);
  const table = page.getByRole("table", { name: /Lookup time/ });
  await expect(table).toContainText("1,000,000,000 ms");
  const headers = table.locator("thead th");
  await expect(headers).toHaveText(["#", "Attempt", "Outcome", "Value"]);
  const value = table.locator("tbody tr").first().locator(".chart-value");
  expect(await value.evaluate(el => getComputedStyle(el).textAlign)).toBe("right");
  expect(Number(await value.evaluate(el => getComputedStyle(el).fontWeight))).toBeGreaterThanOrEqual(700);
  expect(await sideways(page)).toBe(0);
});


test("attempt notes remain readable on a narrow table without crowding the values", async ({ page, server }) => {
  server.jobs = [job({ charts: [attempts, compare] })];
  await page.goto(`/j/${JOB}`);
  const table = page.getByRole("table", { name: /Lookup time/ });
  await expect(table).toBeVisible();
  expect((await table.boundingBox())!.width).toBeLessThanOrEqual(600);
  await expect(table.locator("thead th")).toHaveText(["#", "Attempt", "Outcome", "Value"]);
  await expect(page.getByRole("table", { name: /Tasks solved/ }).locator("thead th")).toHaveText(["Label", "Value"]);
  const row = table.getByRole("row", { name: /Smaller index pages/ });
  for (const width of [1280, 390, 320]) {
    await page.setViewportSize({ width, height: 844 });
    await expect(row.locator(".chart-note")).toHaveCount(1);
    await expect(row.getByText("No faster", { exact: true })).toBeVisible();
    await expect(row.getByText("318 ms")).toBeVisible();
    await expect(row.getByText("Dropped", { exact: true })).toBeVisible();
    expect(await sideways(page)).toBe(0);
    const gap = await row.evaluate(el => {
      const value = el.querySelector(".chart-value")!;
      const outcome = el.querySelector(".chart-outcome")!;
      return parseFloat(getComputedStyle(value).paddingLeft) + parseFloat(getComputedStyle(outcome).paddingRight);
    });
    expect(gap).toBeGreaterThanOrEqual(8);
  }
});
