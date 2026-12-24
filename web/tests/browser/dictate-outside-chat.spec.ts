import { CHAT, JOB, expect, job, sideways, test } from "./job-fixtures";

test.beforeEach(async ({ page, server }) => {
  server.jobs = [job()];
  server.on["GET /api/voice"] = route => route.fulfill({ json: { available: true } });
  server.on["POST /api/transcribe"] = route => route.fulfill({ json: { text: "use less memory" } });
  await page.addInitScript(() => {
    const state = { starts: 0, stops: 0 };
    Object.assign(window, { testMicrophone: state });
    Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: {
      getUserMedia: async () => { state.starts++; return { getTracks: () => [{ stop: () => state.stops++ }] }; },
    } });
    Object.defineProperty(window, "MediaRecorder", { configurable: true, value: class {
      state = "inactive"; mimeType = "audio/webm";
      ondataavailable: ((e: { data: Blob }) => void) | null = null;
      onstop: (() => void) | null = null;
      start() { this.state = "recording"; }
      stop() { this.state = "inactive"; this.ondataavailable?.({ data: new Blob(["sound"]) }); this.onstop?.(); }
    } });
  });
});

const microphone = (page: import("@playwright/test").Page) => page.evaluate(() => (window as any).testMicrophone);

test("a job is steered by voice", async ({ page, server }) => {
  server.on[`POST /api/chats/${CHAT}/jobs/${JOB}/messages`] = route => route.fulfill({ json: { job: server.jobs[0] } });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/j/${JOB}`);
  const field = page.getByRole("textbox", { name: "Steer it, or ask why" });
  await field.fill("Please");
  await page.getByRole("button", { name: "Dictate", exact: true }).click();
  await expect(page.getByRole("button", { name: "Send", exact: true })).toBeDisabled();
  await page.getByRole("button", { name: "Stop dictating" }).click();
  await expect(field).toHaveValue("Please use less memory");
  expect(await microphone(page)).toEqual({ starts: 1, stops: 1 });
  expect(await sideways(page)).toBe(0);
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(page.getByText("Passed on.")).toBeVisible();
  expect(server.calls.find(call => call.path.endsWith("/messages"))?.body.text).toBe("Please use less memory");
});

test("new work is asked for by voice, and leaving the page lets go of the microphone", async ({ page }) => {
  await page.goto("/work");
  await page.getByRole("button", { name: "Dictate", exact: true }).click();
  await page.getByRole("button", { name: "Stop dictating" }).click();
  await expect(page.getByRole("textbox", { name: "What else needs doing?" })).toHaveValue("use less memory");
  await page.getByRole("button", { name: "Dictate", exact: true }).click();
  await page.getByRole("button", { name: "Stop dictating" }).waitFor();
  await page.getByRole("link", { name: "See the work" }).or(page.getByRole("link", { name: "Faster memory lookup" })).first().click();
  await expect(page).toHaveURL(new RegExp(`/j/${JOB}$`));
  await expect.poll(() => microphone(page)).toEqual({ starts: 2, stops: 2 });
});

test("without transcription there is no microphone", async ({ page, server }) => {
  server.on["GET /api/voice"] = route => route.fulfill({ json: { available: false } });
  const asked = page.waitForResponse("**/api/voice");
  await page.goto("/work");
  await asked;
  await expect(page.getByRole("textbox", { name: "What else needs doing?" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Dictate", exact: true })).toHaveCount(0);
});
