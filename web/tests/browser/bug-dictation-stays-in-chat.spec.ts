import { test, expect, existingChat } from "./fixtures";

test("dictation stays with its chat and switching stops its microphone", async ({ page }) => {
  const other = { ...existingChat, id: "1111111111111111", title: "Other chat" };
  await page.route("**/api/chats", (route) => route.request().method() === "GET"
    ? route.fulfill({ json: { chats: [existingChat, other] } }) : route.fallback());
  await page.route(`**/api/chats/${other.id}`, (route) => route.fulfill({ json: { chat: other, messages: [], previews: {} } }));
  await page.route("**/api/voice", (route) => route.fulfill({ json: { available: true } }));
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
      stop() {
        this.state = "inactive";
        this.ondataavailable?.({ data: new Blob(["recorded audio"], { type: "audio/webm" }) });
        this.onstop?.();
      }
    } });
  });
  let arrived!: () => void;
  let release!: () => void;
  const transcribing = new Promise<void>((resolve) => { arrived = resolve; });
  const held = new Promise<void>((resolve) => { release = resolve; });
  await page.route("**/api/transcribe", async (route) => {
    arrived();
    await held;
    await route.fulfill({ json: { text: "private dictated words" } });
  });
  await page.goto(`/c/${existingChat.id}`);
  const composer = page.getByRole("textbox", { name: "Message", exact: true });
  await page.getByRole("button", { name: "Dictate", exact: true }).click();
  await page.getByRole("button", { name: "Stop dictating" }).click();
  await transcribing;
  await page.getByRole("link", { name: "Other chat" }).click();
  await expect(composer).toHaveValue("");
  const response = page.waitForResponse("**/api/transcribe");
  release();
  await response;
  await page.evaluate(() => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  await expect(composer).toHaveValue("");
  await page.getByRole("link", { name: existingChat.title! }).click();
  await expect(composer).toHaveValue("private dictated words");

  // Leaving during capture releases the microphone rather than recording in the next chat.
  await page.getByRole("button", { name: "Dictate", exact: true }).click();
  await page.getByRole("button", { name: "Stop dictating" }).waitFor();
  await page.getByRole("link", { name: "Other chat" }).click();
  await expect.poll(() => page.evaluate(() => (window as unknown as { testMicrophone: { starts: number; stops: number } }).testMicrophone))
    .toEqual({ starts: 2, stops: 2 });
  await expect(page.getByRole("button", { name: "Stop dictating" })).toHaveCount(0);

  // New chat is one shared draft: returning before transcription finishes must not
  // leave the result in a hidden snapshot that the next navigation overwrites.
  let newArrived!: () => void;
  let releaseNew!: () => void;
  const newTranscribing = new Promise<void>((resolve) => { newArrived = resolve; });
  const newHeld = new Promise<void>((resolve) => { releaseNew = resolve; });
  await page.route("**/api/transcribe", async (route) => {
    newArrived();
    await newHeld;
    await route.fulfill({ json: { text: "new chat dictated words" } });
  });
  const newChat = page.locator("#chat-sidebar").getByRole("button", { name: "New chat" });
  await newChat.click();
  await page.getByRole("button", { name: "Dictate", exact: true }).click();
  await page.getByRole("button", { name: "Stop dictating" }).click();
  await newTranscribing;
  await page.getByRole("link", { name: existingChat.title! }).click();
  await newChat.click();
  await composer.fill("New draft");
  releaseNew();
  await expect(composer).toHaveValue("New draft new chat dictated words");
  await page.getByRole("link", { name: existingChat.title! }).click();
  await newChat.click();
  await expect(composer).toHaveValue("New draft new chat dictated words");

  // Sending from a new chat while recording is not leaving it: the recording goes on.
  const created = { ...existingChat, id: "2222222222222222", title: "Created chat" };
  await page.route("**/api/chats", (route) => route.request().method() === "POST"
    ? route.fulfill({ json: { chat: created } }) : route.fallback());
  await page.route(`**/api/chats/${created.id}`, (route) => route.fulfill({ json: { chat: created, messages: [], previews: {} } }));
  await page.route(`**/api/chats/${created.id}/messages`, (route) => route.fulfill({ json: { messages: [] } }));
  await page.getByRole("button", { name: "Dictate", exact: true }).click();
  await page.getByRole("button", { name: "Stop dictating" }).waitFor();
  await composer.press("Enter");
  await expect(page).toHaveURL(`/c/${created.id}`);
  await expect(page.getByRole("button", { name: "Stop dictating" })).toBeVisible();
  await expect(page.getByText("Dictation was canceled when you left the chat.")).toHaveCount(0);
});


test("a microphone permission granted after navigating away is released", async ({ page }) => {
  const other = { ...existingChat, id: "1111111111111111", title: "Other chat" };
  await page.route("**/api/chats", (route) => route.request().method() === "GET"
    ? route.fulfill({ json: { chats: [existingChat, other] } }) : route.fallback());
  await page.route(`**/api/chats/${other.id}`, (route) => route.fulfill({ json: { chat: other, messages: [], previews: {} } }));
  await page.route("**/api/voice", (route) => route.fulfill({ json: { available: true } }));
  await page.addInitScript(() => {
    const state: { stopped: number; resolve?: (stream: unknown) => void } = { stopped: 0 };
    Object.assign(window, { delayedMicrophone: state });
    Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: {
      getUserMedia: () => new Promise((resolve) => { state.resolve = resolve; }),
    } });
    Object.defineProperty(window, "MediaRecorder", { configurable: true, value: class {
      state = "inactive"; onstop: (() => void) | null = null;
      start() { this.state = "recording"; }
      stop() { this.state = "inactive"; this.onstop?.(); }
    } });
  });
  await page.goto(`/c/${existingChat.id}`);
  await page.getByRole("button", { name: "Dictate", exact: true }).click();
  await expect.poll(() => page.evaluate(() => !!(window as unknown as { delayedMicrophone: { resolve?: unknown } }).delayedMicrophone.resolve)).toBe(true);
  await page.getByRole("link", { name: "Other chat" }).click();
  await page.evaluate(() => {
    const state = (window as unknown as { delayedMicrophone: { stopped: number; resolve: (stream: unknown) => void } }).delayedMicrophone;
    state.resolve({ getTracks: () => [{ stop: () => state.stopped++ }] });
  });
  await expect.poll(() => page.evaluate(() => (window as unknown as { delayedMicrophone: { stopped: number } }).delayedMicrophone.stopped)).toBe(1);
  await expect(page.getByRole("button", { name: "Stop dictating" })).toHaveCount(0);
});
