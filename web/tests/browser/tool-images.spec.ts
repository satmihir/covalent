import type { Action, ServerEvent } from "../../src/api";
import { chat, emit, expect, message, openChat, test } from "./confirmation-fixtures";

// Two locally generated, single-row PNGs (4 red pixels and 3 blue pixels).
const red = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAQAAAABCAIAAAB2XpiaAAAADUlEQVR4nGO4w8AARwAZ1QNx3A+qswAAAABJRU5ErkJggg==", "base64");
const blue = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAMAAAABCAIAAACUgoPjAAAADUlEQVR4nGNgYLgDQQAKWgKVw10bbgAAAABJRU5ErkJggg==", "base64");

test("images from one tool result stay in order through live activity, completion, and reload", async ({ page, fixture }) => {
  const path = `/api/chats/${chat.id}`;
  const redPath = `${path}/tool-images/first%2Fframe%20%231`;
  const bluePath = `${path}/tool-images/second`;
  const missingPath = `${path}/tool-images/missing`;
  const generatedPath = `${path}/files/generated.png`;
  for (const [url, body] of [[redPath, red], [bluePath, blue], [generatedPath, red]] as const) {
    await page.route((requestUrl) => requestUrl.pathname === url, (route) => route.fulfill({ contentType: "image/png", body }));
  }
  await page.route(`**${missingPath}`, (route) => route.fulfill({ status: 404, body: "Not found" }));

  const label = '<a href="https://example.invalid/">First frame</a>';
  const captured = "2026-06-15T18:34:00.000Z";
  const call: Action = {
    call_id: "capture-1", tool: "mcp_call", state: "done", target: null, operation: null, error: null,
    image_source: { server: "screen", tool: "capture" },
    image_unavailable: true,
    images: [
      { id: "first/frame #1", width: 4, height: 1, label, captured_at_ms: Date.parse(captured) },
      { id: "second", width: 3, height: 1 },
      { id: "missing", width: 4, height: 1, label: "Missing frame" },
    ],
  };
  const activity = [call, { ...call, call_id: "capture-2", images: undefined, image_unavailable: true }];
  const pending = message({ widget: undefined, status: "pending", text: "" });
  fixture.messages = [pending];
  await openChat(page);

  const reply = page.locator(".row.assistant");
  const groups = reply.getByRole("group", { name: "Images from screen · capture", exact: true });
  const toggle = reply.getByRole("button", { name: "2 actions", exact: true });
  const frames = groups.first().getByRole("img");
  const finished = "I captured two frames.";
  const checkFrames = async () => {
    await expect(groups).toHaveCount(2);
    await expect(groups.first().getByText("Image unavailable.", { exact: true })).toBeVisible();
    await expect(groups.first().getByText("Missing frame", { exact: true })).toBeVisible();
    await expect(groups.first().getByText("Some tool images are unavailable.", { exact: true })).toBeVisible();
    await expect(groups.last().getByText("Tool images unavailable.", { exact: true })).toBeVisible();
    await expect(frames).toHaveCount(2);
    await expect(frames.nth(0)).toHaveAccessibleName(label);
    await expect(frames.nth(0)).toHaveAttribute("src", redPath);
    await expect(frames.nth(0)).toHaveJSProperty("naturalWidth", 4);
    await expect(frames.nth(1)).toHaveAccessibleName("Tool image 2 from screen · capture");
    await expect(frames.nth(1)).toHaveAttribute("src", bluePath);
    await expect(frames.nth(1)).toHaveJSProperty("naturalWidth", 3);
    await expect(groups.first().locator("figcaption").first()).toContainText(label);
    await expect(groups.first().locator("time")).toHaveAttribute("datetime", captured);
    await expect(groups.first().locator("time")).toBeVisible();
    await expect(groups.first().getByRole("link", { name: "First frame", exact: true })).toHaveCount(0);
    await expect(groups.first().getByRole("link", { name: "Open image at full size" }).first()).toHaveAttribute("href", redPath);
  };

  await expect(reply.locator(".thinking")).toBeVisible();
  await emit(page, { type: "activity", chat_id: chat.id, message_id: pending.id, activity } satisfies ServerEvent);
  await checkFrames();
  await expect(toggle).toHaveCount(0);
  await expect(reply.getByText(finished, { exact: true })).toHaveCount(0);

  const final = message({ ...pending, status: "complete", text: finished, activity, images: [{ name: "generated.png", width: 4, height: 1 }] });
  fixture.messages = [final];
  await emit(page, { type: "message", message: final } satisfies ServerEvent);
  const checkComplete = async () => {
    await expect(reply.getByText(finished, { exact: true })).toBeVisible();
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await checkFrames();
    const generated = reply.getByRole("img", { name: "Generated image", exact: true });
    await expect(generated).toHaveAttribute("src", generatedPath);
    await expect(generated).toHaveJSProperty("naturalWidth", 4);
  };
  await checkComplete();
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(reply.getByText("Finished an MCP tool call", { exact: true })).toHaveCount(2);
  await expect(reply.getByRole("img")).toHaveCount(3);

  await page.reload();
  await checkComplete();
});
