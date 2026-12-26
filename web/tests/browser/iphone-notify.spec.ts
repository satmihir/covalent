import { expect, job, test } from "./job-fixtures";

/** app stands in for the iPhone app, which answers the page with iOS's own state. */
const app = (answer: string) => {
  const w = window as any;
  w.posted = [];
  const on = { state: "on", token: "a1".repeat(32), app: "local.covalent.app" };
  let state: any = { state: "off" };
  const covalentNotifications = { postMessage: async (message: string) => {
    w.posted.push(message);
    if (message === "ask") state = answer === "on" ? on : { state: answer };
    return state;
  } };
  Object.defineProperty(window, "webkit", { value: { messageHandlers: { covalent: { postMessage() {} }, covalentNotifications } } });
};
const phones = (server: any) => server.calls.filter((c: any) => c.path === "/api/push/phones").map((c: any) => c.body);

test("the iPhone app is signed up on a click and can be tried", async ({ page, server }) => {
  (server.push as any).phone = true;
  server.on["POST /api/push/phones"] = route => route.fulfill({ json: {} });
  server.on["POST /api/push/test"] = route => route.fulfill({ json: {} });
  await page.addInitScript(app, "on");
  await page.goto("/work");
  const button = page.getByRole("button", { name: "Turn on notifications" });
  await expect(button).toBeVisible();
  expect(await page.evaluate(() => (window as any).posted)).not.toContain("ask");
  expect(phones(server)).toEqual([]);
  await button.click();
  await expect(page.getByText("Notifications are on for this iPhone.")).toBeVisible();
  expect(phones(server)).toEqual([{ token: "a1".repeat(32), app: "local.covalent.app" }]);
  await page.getByRole("button", { name: "Send a test" }).click();
  await expect(page.getByText(/^Sent\./)).toBeVisible();
  expect(server.calls.find(c => c.path === "/api/push/test")?.body).toEqual({ phone: "a1".repeat(32) });
});

test("a refusal, and a missing Apple key, are explained in the app", async ({ page, server }) => {
  server.on["POST /api/push/phones"] = route => route.fulfill({ json: {} });
  await page.addInitScript(app, "denied");
  await page.goto("/work");
  await page.getByRole("button", { name: "Turn on notifications" }).click();
  await expect(page.getByText(/iPhone's Settings/)).toBeVisible();
  const other = await page.context().newPage();
  await other.addInitScript(app, "on");
  await other.goto("/work");
  await other.getByRole("button", { name: "Turn on notifications" }).click();
  await expect(other.getByText(/no Apple push key yet/)).toBeVisible();
});

test("a tapped notification opens its job without loading the page again", async ({ page, server }) => {
  server.jobs = [job()];
  await page.addInitScript(app, "on");
  await page.goto("/work");
  await expect(page.getByRole("article")).toBeVisible();
  await page.evaluate(() => { (window as any).same = true; (window as any).covalentOpen("/j/00000000000000a1"); });
  await expect(page).toHaveURL("/j/00000000000000a1");
  await expect(page.getByRole("heading", { name: "Faster memory lookup" }).first()).toBeVisible();
  expect(await page.evaluate(() => (window as any).same)).toBe(true);
});
