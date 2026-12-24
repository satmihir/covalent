import { test, expect, existingChat } from "./fixtures";

test("absolute activity in this chat's workspace opens and marks its file", async ({ page }) => {
  // A chat ID and its separately allocated workspace directory name are not the same.
  const workspace = "aaaaaaaaaaaaaaaa";
  const chat = { ...existingChat, workspace };
  const own = `/data/workspaces/${workspace}/example.txt`;
  const normalized = `/custom/workspaces/projects/data/workspaces/${workspace}/dir/../example.txt`;
  const foreign = "/data/workspaces/bbbbbbbbbbbbbbbb/forbidden.txt";
  const chatIdIsNotWorkspace = `/data/workspaces/${chat.id}/forbidden.txt`;
  const escape = `/data/workspaces/${workspace}/../forbidden.txt`;
  const prefixEscape = `/data/workspaces/bbbbbbbbbbbbbbbb/../${workspace}/forbidden.txt`;
  const nestedForeign = `/data/workspaces/bbbbbbbbbbbbbbbb/workspaces/${workspace}/forbidden.txt`;
  const action = (target: string, i: number) => ({
    call_id: `action-${i}`, tool: "write_file", target, state: "done", operation: "create", error: null,
  });
  await page.route(`**/api/chats/${chat.id}`, (route) => route.fulfill({ json: { chat, previews: {}, messages: [{
    id: "reply", chat_id: chat.id, role: "assistant", text: "Created the file.", status: "complete",
    reason: null, created_at_ms: chat.created_at_ms, sources: [], images: [], attachments: [],
    activity: [own, normalized, foreign, chatIdIsNotWorkspace, escape, prefixEscape, nestedForeign].map(action),
  }] } }));
  await page.route(`**/api/chats/${chat.id}/files`, (route) => route.fulfill({ json: { files: [
    { path: "example.txt", size: 21, modified_at_ms: 1 },
    { path: "forbidden.txt", size: 4, modified_at_ms: 1 },
  ], more: false } }));
  await page.goto(`/c/${chat.id}`);
  const panel = page.getByRole("complementary", { name: "Files" });
  await page.getByRole("button", { name: "Files", exact: true }).click();
  await expect(panel.getByRole("button", { name: /example\.txt/ }).locator('[title="Changed by the latest reply"]')).toBeVisible();
  await expect(panel.getByRole("button", { name: /forbidden\.txt/ }).locator('[title="Changed by the latest reply"]')).toHaveCount(0);
  await panel.getByRole("button", { name: "Close files" }).click();
  await page.getByRole("button", { name: "7 actions" }).click();
  for (const path of [own, normalized]) {
    await page.getByRole("button", { name: `Created ${path}`, exact: true }).click();
    await expect(panel).toContainText("Browser fixture file.");
    await expect(panel.getByRole("link", { name: "Download", exact: true })).toHaveAttribute("href", `/api/chats/${chat.id}/files/example.txt`);
    await panel.getByRole("button", { name: "Close files" }).click();
  }
  // An unrelated workspace or a path that climbs out must not open the local namesake.
  for (const path of [foreign, chatIdIsNotWorkspace, escape, prefixEscape, nestedForeign]) {
    await page.getByRole("button", { name: `Created ${path}`, exact: true }).click();
    await expect(panel).toContainText("This file is no longer in the folder.");
    await expect(panel.getByRole("link", { name: "Download", exact: true })).toHaveCount(0);
    await panel.getByRole("button", { name: "Close files" }).click();
  }
});
