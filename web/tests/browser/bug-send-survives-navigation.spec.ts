import { test, expect, existingChat } from "./fixtures";

test("navigation during an upload does not abandon the submitted message", async ({ page }) => {
  const other = { ...existingChat, id: "1111111111111111", title: "Other chat" };
  await page.route("**/api/chats", (route) => route.request().method() === "GET"
    ? route.fulfill({ json: { chats: [existingChat, other] } }) : route.fallback());
  await page.route(`**/api/chats/${other.id}`, (route) => route.fulfill({ json: { chat: other, messages: [], previews: {} } }));
  let started!: () => void;
  let release!: () => void;
  let posted!: (data: { text: string; attachments: string[] }) => void;
  const uploadStarted = new Promise<void>((resolve) => { started = resolve; });
  const uploadHeld = new Promise<void>((resolve) => { release = resolve; });
  const sent = new Promise<{ text: string; attachments: string[] }>((resolve) => { posted = resolve; });
  await page.route(`**/api/chats/${existingChat.id}/files/notes.txt`, async (route) => {
    started();
    await uploadHeld;
    await route.fulfill({ json: { path: "notes.txt", size: 9 } });
  });
  await page.route(`**/api/chats/${existingChat.id}/messages`, async (route) => {
    const body = route.request().postDataJSON();
    posted(body);
    const common = { chat_id: existingChat.id, status: "complete", reason: null, created_at_ms: Date.now(), sources: [], images: [], activity: [], attachments: [] };
    await route.fulfill({ json: { messages: [
      { ...common, id: body.request_id, role: "user", text: body.text, attachments: [{ path: "notes.txt", size: 9 }] },
      { ...common, id: "reply", role: "assistant", text: "Received" },
    ] } });
  });

  await page.goto(`/c/${existingChat.id}`);
  await page.getByRole("link", { name: "Other chat" }).click();
  await page.getByRole("link", { name: existingChat.title! }).click();
  await page.locator('input[type="file"]').setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("important") });
  const composer = page.getByRole("textbox", { name: "Message", exact: true });
  await composer.fill("Please read these notes");
  await page.getByRole("button", { name: "Send message" }).click();
  await uploadStarted;
  await composer.fill("A new draft for this chat");
  // Back, and the sidebar, work while the upload is held; the message stays with its chat.
  await page.goBack();
  await expect(page).toHaveURL(`/c/${other.id}`);
  await expect(composer).toHaveValue("");
  await expect(page.getByText("Please read these notes")).toHaveCount(0);
  await page.getByRole("link", { name: existingChat.title! }).click();
  await expect(page.getByText("Please read these notes")).toBeVisible();
  await expect(composer).toHaveValue("A new draft for this chat");
  await page.getByRole("button", { name: `Archive ${existingChat.title}` }).click();
  await expect(page.getByText("Wait for the message to finish sending before archiving this chat.")).toBeVisible();
  await page.getByRole("link", { name: "Other chat" }).click();
  await expect(page).toHaveURL(`/c/${other.id}`);
  release();
  expect(await sent).toMatchObject({ text: "Please read these notes", attachments: ["notes.txt"] });
  await expect(page.getByText("Received", { exact: true })).toHaveCount(0);
  await page.getByRole("link", { name: existingChat.title! }).click();
  await expect(composer).toHaveValue("A new draft for this chat");
});


test("new-chat creation and a failed upload keep work in the originating chat", async ({ page }) => {
  const created = { ...existingChat, id: "2222222222222222", title: "Created chat" };
  let createStarted!: () => void;
  let release!: () => void;
  const started = new Promise<void>((resolve) => { createStarted = resolve; });
  const held = new Promise<void>((resolve) => { release = resolve; });
  await page.route("**/api/chats", async (route) => {
    if (route.request().method() === "GET") return route.fallback();
    createStarted();
    await held;
    return route.fulfill({ json: { chat: created } });
  });
  await page.route(`**/api/chats/${created.id}`, (route) => route.fulfill({ json: { chat: created, messages: [], previews: {} } }));
  await page.route(`**/api/chats/${created.id}/files/fail.txt`, (route) => route.fulfill({ status: 500, json: { message: "Upload failed" } }));
  await page.goto("/");
  await page.locator('input[type="file"]').setInputFiles({ name: "fail.txt", mimeType: "text/plain", buffer: Buffer.from("contents") });
  const composer = page.getByRole("textbox", { name: "Message", exact: true });
  await composer.fill("First new-chat message");
  await page.getByRole("button", { name: "Send message" }).click();
  await started;
  await page.getByRole("link", { name: existingChat.title! }).click();
  await expect(page).toHaveURL(`/c/${existingChat.id}`);
  release();
  await expect(page.getByText(/A message in another chat was not sent: Upload failed/)).toBeVisible();
  await expect(page).toHaveURL(`/c/${existingChat.id}`);
  await expect(composer).toHaveValue("");
  await expect(page.getByRole("button", { name: "Remove fail.txt" })).toHaveCount(0);
  await page.getByRole("link", { name: "Created chat" }).click();
  await expect(composer).toHaveValue("First new-chat message");
  await expect(page.getByRole("button", { name: "Remove fail.txt" })).toBeVisible();
});
