import { test, expect } from "@playwright/test";

test("a successful live-session send does not erase the next draft", async ({ page }) => {
  const id = "0123456789abcdef";
  // A real live session accepts messages even while its current turn is working.
  const view = {
    seq: 1, session_id: id, name: "taskone", repo: "me/demo", model: "gpt-6-luna", effort: "medium",
    live: true, state: "working", rows: [], run: { run_id: "run-1", activity: "model" },
    preview: "", approvals: { available: true, reason: null }, consent: null, resolved: null,
  };
  let received!: () => void;
  let release!: () => void;
  const requestArrived = new Promise<void>((resolve) => { received = resolve; });
  const responseAllowed = new Promise<void>((resolve) => { release = resolve; });
  await page.route("**/api/**", async (route) => {
    const path = new URL(route.request().url()).pathname;
    if (path === `/api/coding-sessions/${id}/events`) {
      await route.fulfill({ contentType: "text/event-stream", body: `retry: 600000\ndata: ${JSON.stringify({ type: "snapshot", seq: 1, view })}\n\n` });
    } else if (path === `/api/coding-sessions/${id}/messages` && route.request().method() === "POST") {
      expect(route.request().postDataJSON().text).toBe("First instruction");
      received();
      await responseAllowed;
      await route.fulfill({ json: { queued: true } });
    } else {
      await route.fulfill({ status: 404, json: { error: "unexpected" } });
    }
  });
  await page.goto(`/s/${id}`);
  const composer = page.getByRole("textbox", { name: "Message the session" });
  await composer.fill("First instruction");
  await page.getByRole("button", { name: "Send" }).click();
  await requestArrived;
  // Words already sent leave the box, so typing on does not repeat them.
  await expect(composer).toHaveValue("");
  await composer.fill("Next instruction, not sent yet");
  release();
  await expect(page.getByText("Queued: it starts when the current turn ends.")).toBeVisible();
  await expect(composer).toHaveValue("Next instruction, not sent yet");
});
