import { existingChat, expect, test } from "./fixtures";

const common = {
  chat_id: existingChat.id, status: "complete", reason: null, created_at_ms: existingChat.created_at_ms,
  sources: [], images: [], activity: [], attachments: [],
};
const prompt = { ...common, id: "first", role: "user", text: "Plan a route" };
const reply = { ...common, id: "last", role: "assistant", text: "Take the train." };
const notice = { ...common, id: "notice", role: "notice", text: "Coding session ended" };
const fork = { ...existingChat, id: "1111111111111111", title: "Fork of route", workspace_shared: true };
const path = `/c/${existingChat.id}`;
const endpoint = `**/api/chats/${existingChat.id}`;
const action = { name: "Fork from here" };

test.beforeEach(async ({ page }) => {
  await page.route("**/api/chats", (route) => route.fulfill({ json: { chats: [existingChat], fork_available: true } }));
});

for (const available of [undefined, false]) {
  test(`hide fork when the capability is ${available}`, async ({ page }) => {
    await page.route("**/api/chats", (route) => route.fulfill({ json: { chats: [existingChat], fork_available: available } }));
    await page.goto(path);
    await expect(page.getByRole("button", { name: "Copy" })).toBeVisible();
    await expect(page.getByRole("link", { name: existingChat.title! })).toBeVisible();
    await expect(page.getByRole("button", action)).toHaveCount(0);
  });
}

test("fork through a prompt, keep the original draft and disclose the shared live folder in both chats", async ({ page }) => {
  const posted: unknown[] = [];
  let deleted = false;
  await page.route("**/api/chats", (route) => route.fulfill({ json: {
    fork_available: true,
    chats: posted.length && !deleted ? [fork, { ...existingChat, workspace_shared: true }] : [{ ...existingChat, workspace_shared: false }],
  } }));
  await page.route(endpoint, (route) => route.fulfill({ json: { chat: { ...existingChat, workspace_shared: posted.length > 0 }, messages: [prompt, reply, notice], previews: {} } }));
  await page.route(`${endpoint}/fork`, (route) => {
    expect(route.request().method()).toBe("POST");
    posted.push(route.request().postDataJSON());
    return route.fulfill({ json: { chat: fork } });
  });
  await page.route(`**/api/chats/${fork.id}`, (route) => {
    if (route.request().method() === "DELETE") {
      deleted = true;
      return route.fulfill({ json: {} });
    }
    return route.fulfill({ json: { chat: fork, messages: [{ ...prompt, chat_id: fork.id, id: "copy" }], previews: {} } });
  });
  await page.goto(path);
  const composer = page.getByRole("textbox", { name: "Message", exact: true });
  await composer.fill("Original draft");
  const buttons = page.getByRole("button", action);
  await expect(buttons).toHaveCount(2);
  await buttons.first().click();
  const dialog = page.getByRole("dialog", action);
  await expect(dialog).toContainText("through this message, using current instructions and tools");
  await expect(dialog).toContainText("same live files");
  await expect(dialog).toContainText("does not roll files back");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).not.toBeVisible();
  expect(posted).toEqual([]);
  await buttons.first().click();
  await dialog.getByRole("button", { name: "Fork" }).click();
  await expect(page).toHaveURL(`/c/${fork.id}`);
  expect(posted).toEqual([{ message_id: prompt.id }]);
  await expect(page.getByText(prompt.text)).toBeVisible();
  await expect(page.getByText(reply.text)).toHaveCount(0);
  await expect(composer).toHaveValue("");
  const shared = page.getByText(/Shared files: edits and deletions/);
  await expect(shared).toBeVisible();
  await page.goBack();
  await expect(page.getByText(reply.text)).toBeVisible();
  await expect(composer).toHaveValue("Original draft");
  await expect(shared).toBeVisible();
  await page.getByRole("link", { name: fork.title }).hover();
  await page.getByRole("button", { name: `Delete ${fork.title}` }).click();
  await expect(page.getByRole("dialog")).toContainText("including an archived chat");
  await page.getByRole("dialog").getByRole("button", { name: "Delete" }).click();
  await expect(page.getByRole("link", { name: fork.title })).toHaveCount(0);
  await expect(shared).not.toBeVisible();
  await expect(composer).toHaveValue("Original draft");
});

test("fork the latest reply, handle rejection, and never navigate over a later selection", async ({ page }) => {
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  const posted: unknown[] = [];
  await page.route(endpoint, (route) => route.fulfill({ json: { chat: existingChat, messages: [prompt, reply], previews: {} } }));
  await page.route(`${endpoint}/fork`, async (route) => {
    posted.push(route.request().postDataJSON());
    if (posted.length === 1) return route.fulfill({ status: 409, json: { error: "busy", message: "Wait for this chat." } });
    await held;
    return route.fulfill({ json: { chat: fork } });
  });
  await page.goto("/");
  await page.getByRole("link", { name: existingChat.title! }).click();
  await page.getByRole("button", action).last().click();
  const dialog = page.getByRole("dialog", action);
  const confirm = dialog.getByRole("button", { name: "Fork" });
  await confirm.click();
  await expect(dialog.getByRole("alert")).toHaveText("Wait for this chat.");
  await expect(page).toHaveURL(path);
  await confirm.click();
  await expect(confirm).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  await page.goBack();
  await expect(dialog).not.toBeVisible();
  release();
  await expect(page.getByRole("link", { name: fork.title })).toBeVisible();
  await expect(page).toHaveURL("/");
  expect(posted).toEqual([{ message_id: reply.id }, { message_id: reply.id }]);
});

for (const state of ["busy", "archived", "no folder"]) {
  test(`cannot fork a chat: ${state}`, async ({ page }) => {
    const chat = { ...existingChat, archived_at_ms: state === "archived" ? 1 : null, workspace: state === "no folder" ? null : existingChat.workspace };
    const messages = [prompt, state === "busy" ? { ...reply, status: "pending" } : reply];
    await page.route(endpoint, (route) => route.fulfill({ json: { chat, messages, previews: {} } }));
    await page.goto(path);
    await expect(page.getByText(prompt.text)).toBeVisible();
    await expect(page.getByRole("button", action)).toHaveCount(0);
  });
}

test("an archived sibling still counts even when absent from the sidebar", async ({ page }) => {
  const chat = { ...existingChat, workspace_shared: true };
  await page.route("**/api/chats", (route) => route.fulfill({ json: { chats: [chat] } }));
  await page.route(endpoint, (route) => route.fulfill({ json: { chat, messages: [prompt], previews: {} } }));
  await page.goto(path);
  await expect(page.getByText(/Shared files: edits and deletions/)).toBeVisible();
});
