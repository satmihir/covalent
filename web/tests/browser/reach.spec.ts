import { expect, test } from "./job-fixtures";

test("loading and saving failures keep the true switches and can be retried", async ({ page, server }) => {
  let allowLoad = false;
  server.on["GET /api/push"] = route => !allowLoad
    ? route.fulfill({ status: 503, json: { message: "Not available yet." } })
    : route.fulfill({ json: server.push });
  server.on["PUT /api/push/prefs"] = route => route.fulfill({ status: 503, json: { message: "Try later." } });
  await page.goto("/work");
  await expect(page.getByRole("alert").filter({ hasText: "Not available yet" })).toBeVisible();
  await expect(page.getByRole("switch")).toHaveCount(0);
  allowLoad = true;
  await page.getByRole("button", { name: "Try again" }).click();
  const toggle = page.getByRole("switch", { name: "When a job is finished" });
  await expect(toggle).toBeChecked();
  await toggle.click();
  await expect(page.getByRole("alert").filter({ hasText: "Try later" })).toBeVisible();
  await expect(toggle).toBeChecked();
  expect(server.calls.find(c => c.path === "/api/push/prefs")?.body).toEqual({ ended: false });
});

test("dismissed permission is not blocked; a later click can subscribe", async ({ page, server }) => {
  server.on["POST /api/push/subscriptions"] = route => route.fulfill({ json: {} });
  await page.addInitScript(() => {
    const w = window as any;
    w.asked = 0;
    w.Notification = class { static permission = "default"; static requestPermission = () => Promise.resolve(++w.asked === 1 ? "default" : "granted"); };
    w.PushManager = class {};
    const reg = { pushManager: { getSubscription: async () => null, subscribe: async () => ({ toJSON: () => ({ endpoint: "https://push.example/sub" }) }) } };
    Object.defineProperty(navigator, "serviceWorker", { value: { register: async () => reg, ready: Promise.resolve(reg), getRegistration: async () => undefined } });
  });
  await page.goto("/work");
  const button = page.getByRole("button", { name: "Turn on notifications" });
  await button.click();
  await expect(button).toBeEnabled();
  await expect(page.getByText(/blocked/)).toHaveCount(0);
  await button.click();
  await expect(page.getByText("Notifications are on for this device.")).toBeVisible();
  expect(await page.evaluate(() => (window as any).asked)).toBe(2);
});

test("granted permission restores an existing subscription without asking", async ({ page, server }) => {
  server.on["POST /api/push/subscriptions"] = route => route.fulfill({ json: {} });
  await page.addInitScript((key: string) => {
    const w = window as any;
    w.asked = 0;
    w.Notification = class { static permission = "granted"; static requestPermission = () => { w.asked++; return Promise.resolve("granted"); }; };
    w.PushManager = class {};
    const binary = atob(key.replace(/-/g, "+").replace(/_/g, "/") + "=");
    const bytes = Uint8Array.from(binary, c => c.charCodeAt(0));
    const sub = { options: { applicationServerKey: bytes.buffer }, toJSON: () => ({ endpoint: "https://push.example/existing" }) };
    const reg = { pushManager: { getSubscription: async () => sub } };
    Object.defineProperty(navigator, "serviceWorker", { value: { getRegistration: async () => reg } });
  }, server.push.key);
  await page.goto("/work");
  await expect(page.getByText("Notifications are on for this device.")).toBeVisible();
  expect(server.calls.filter(c => c.path === "/api/push/subscriptions").map(c => c.body)).toEqual([{ endpoint: "https://push.example/existing" }]);
  expect(await page.evaluate(() => (window as any).asked)).toBe(0);
});


test("an existing subscription is checked without a button flash or dimming switches", async ({ page, server }) => {
  server.on["POST /api/push/subscriptions"] = route => route.fulfill({ json: {} });
  await page.addInitScript((key: string) => {
    const w = window as any;
    w.Notification = class { static permission = "granted"; };
    w.PushManager = class {};
    const bytes = Uint8Array.from(atob(key.replace(/-/g, "+").replace(/_/g, "/") + "="), c => c.charCodeAt(0));
    const sub = { options: { applicationServerKey: bytes.buffer }, toJSON: () => ({ endpoint: "https://push.example/existing" }) };
    const pending = new Promise(resolve => { w.finishSubscriptionCheck = () => resolve(sub); });
    const reg = { pushManager: { getSubscription: () => pending } };
    Object.defineProperty(navigator, "serviceWorker", { value: { getRegistration: async () => reg } });
  }, server.push.key);
  await page.goto("/work");
  const toggle = page.getByRole("switch", { name: "When a job is finished" });
  await expect(toggle).toBeEnabled();
  await expect(page.getByRole("button", { name: "Turn on notifications" })).toHaveCount(0);
  await expect(page.getByText("Notifications are on for this device.")).toHaveCount(0);
  await page.evaluate(() => (window as any).finishSubscriptionCheck());
  await expect(page.getByText("Notifications are on for this device.")).toBeVisible();
  for (const name of ["When a job is finished", "When a job is stuck on you", "When it runs well over", "When a pull request needs you"]) {
    await page.getByRole("switch", { name }).click();
    await expect(page.getByRole("switch", { name })).not.toBeChecked();
  }
  await expect(page.getByText(/Nothing is sent while all the switches are off/)).toBeVisible();
  await page.getByRole("switch", { name: "When it runs well over" }).click();
  await expect(page.getByText(/Nothing is sent while all the switches are off/)).toHaveCount(0);
});

test("a stalled subscription check eventually allows another attempt", async ({ page, server: _ }) => {
  await page.addInitScript(() => {
    const w = window as any;
    w.Notification = class { static permission = "granted"; };
    w.PushManager = class {};
    Object.defineProperty(navigator, "serviceWorker", { value: { getRegistration: () => new Promise(() => {}) } });
  });
  await page.goto("/work");
  await expect(page.getByRole("switch", { name: "When a job is finished" })).toBeEnabled();
  await expect(page.getByRole("button", { name: "Turn on notifications" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Turn on notifications" })).toBeEnabled({ timeout: 6000 });
});

test("a test goes to this device, and says when it could not", async ({ page, server }) => {
  server.on["POST /api/push/subscriptions"] = route => route.fulfill({ json: {} });
  await page.addInitScript((key: string) => {
    const w = window as any;
    w.Notification = class { static permission = "granted"; };
    w.PushManager = class {};
    const bytes = Uint8Array.from(atob(key.replace(/-/g, "+").replace(/_/g, "/") + "="), c => c.charCodeAt(0));
    const sub = { options: { applicationServerKey: bytes.buffer }, toJSON: () => ({ endpoint: "https://push.example/existing" }) };
    const reg = { pushManager: { getSubscription: async () => sub } };
    Object.defineProperty(navigator, "serviceWorker", { value: { getRegistration: async () => reg } });
  }, server.push.key);
  await page.goto("/work");
  server.on["POST /api/push/test"] = route => route.fulfill({ status: 409, json: { error: "not_sent", message: "This device is not signed up." } });
  await page.getByRole("button", { name: "Send a test" }).click();
  await expect(page.getByRole("alert").filter({ hasText: "not signed up" })).toBeVisible();
  server.on["POST /api/push/test"] = route => route.fulfill({ json: {} });
  await page.getByRole("button", { name: "Send a test" }).click();
  await expect(page.getByText(/^Sent\. If nothing appears/)).toBeVisible();
  expect(server.calls.filter(c => c.path === "/api/push/test").map(c => c.body)).toEqual([{ endpoint: "https://push.example/existing" }, { endpoint: "https://push.example/existing" }]);
});
