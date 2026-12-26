import { expect, test } from "./job-fixtures";

const switches = ["When a job is stuck on you", "When a job is finished", "When it runs well over"];

/** browser stands in for the browser's own push, which needs a real push service. */
const browser = (permission: string) => {
  const w = window as any;
  w.asked = 0;
  w.Notification = class { static permission = "default"; static requestPermission = async () => { w.asked++; w.Notification.permission = permission; return permission; }; };
  w.PushManager = class {};
  const keys = { p256dh: "BNcRdreALRFXTkOOUHK1EtK2wtaz5Ry4YfYCA_0QTpQtUbVlUls0VJXg7A8u-Ts1XbjhazAkj7I99e8QcYP7DkM", auth: "tBHItJI5svbpez7KI4CCXg" };
  let made: any = null;
  const pushManager = {
    getSubscription: async () => made,
    subscribe: async (options: any) => {
      w.subscribed = { visible: options.userVisibleOnly, key: typeof options.applicationServerKey === "string" ? options.applicationServerKey.length : new Uint8Array(options.applicationServerKey.buffer ?? options.applicationServerKey).length };
      const json = { endpoint: "https://push.example/send/1", expirationTime: null, keys };
      made = { ...json, toJSON: () => json, getKey: () => null, unsubscribe: async () => { made = null; return true; } };
      return made;
    },
  };
  const registration: any = { pushManager, active: {}, scope: "/", update: async () => {} };
  Object.defineProperty(navigator, "serviceWorker", { configurable: true, value: Object.assign(new EventTarget(), {
    ready: Promise.resolve(registration), controller: null, register: async (url: string) => { w.worker = String(url); return registration; },
    getRegistration: async () => registration, getRegistrations: async () => [registration] }) });
};

test("the switches say what is sent, and change it", async ({ page, server }) => {
  server.push.prefs.late = false;
  await page.addInitScript(browser, "granted");
  await page.goto("/work");
  await expect(page.getByRole("heading", { name: "When should I reach you?" })).toBeVisible();
  const on = (name: string) => page.getByRole("switch", { name });
  for (const [n, name] of switches.entries()) await expect(on(name)).toBeChecked({ checked: n < 2 });
  await on(switches[1]).click();
  await expect(on(switches[1])).toBeChecked({ checked: false });
  await expect.poll(() => server.calls.filter((c) => c.path === "/api/push/prefs").map((c) => c.body)).toEqual([{ ended: false }]);
  await page.reload();
  await expect(on(switches[1])).toBeChecked({ checked: false });
});

test("the browser is asked only on a click, and then subscribed", async ({ page, server }) => {
  await page.addInitScript(browser, "granted");
  server.on["POST /api/push/subscriptions"] = (route) => route.fulfill({ json: {} });
  await page.goto("/work");
  await expect(page.getByRole("button", { name: "Turn on notifications" })).toBeVisible();
  expect(await page.evaluate(() => (window as any).asked)).toBe(0);
  await page.getByRole("button", { name: "Turn on notifications" }).click();
  await expect.poll(() => server.calls.find((c) => c.path === "/api/push/subscriptions")?.body).toMatchObject({ endpoint: "https://push.example/send/1", keys: { auth: "tBHItJI5svbpez7KI4CCXg" } });
  expect(await page.evaluate(() => (window as any).worker)).toContain("sw.js");
  expect((await page.evaluate(() => (window as any).subscribed)).visible).toBe(true);
  await expect(page.getByRole("button", { name: "Turn on notifications" })).toHaveCount(0);
});

test("a refusal by the browser is explained", async ({ page, server: _ }) => {
  await page.addInitScript(browser, "denied");
  await page.goto("/work");
  await page.getByRole("button", { name: "Turn on notifications" }).click();
  await expect(page.getByText(/blocked|not allowed|browser's settings/i).first()).toBeVisible();
});

test("an iPhone app too old for notifications says how to get them", async ({ page, server: _ }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, "webkit", { value: { messageHandlers: { covalent: { postMessage() {} } } } });
    delete (window as any).PushManager;
  });
  await page.goto("/work");
  await expect(page.getByText(/Install the current one from Xcode/)).toBeVisible();
  await expect(page.getByRole("button", { name: "Turn on notifications" })).toHaveCount(0);
});

test("the page can be installed", async ({ page, request, server: _ }) => {
  await page.goto("/work");
  const href = await page.locator('link[rel="manifest"]').getAttribute("href");
  const manifest = await (await request.get(href!)).json();
  expect(manifest.display).toBe("standalone");
  expect(manifest.icons.some((i: any) => i.type === "image/png" && /192/.test(i.sizes))).toBe(true);
  const worker = await (await request.get("/sw.js")).text();
  for (const event of ["push", "notificationclick"]) expect(worker).toContain(event);
});
