import { expect, test, type Page } from "@playwright/test";

const row = (page: Page, id: string) => page.locator(".chat-row").filter({ has: page.locator(`a[href="/c/${id}"]`) });
const dot = (page: Page, id: string) => row(page, id).locator(".coding-dot");
async function showSidebar(page: Page) {
  const sidebar = page.locator("#chat-sidebar");
  if (!(await sidebar.isVisible()) || await sidebar.evaluate((el) => el.getBoundingClientRect().left < 0)) {
    // One shared control reopens a collapsed persistent sidebar or the phone drawer.
    await page.locator('button[aria-label="Open sidebar"]:visible').click();
  }
  await expect(sidebar).toBeVisible();
  // A transformed, offscreen phone drawer still counts as CSS-visible. Wait for it to slide in.
  await expect.poll(() => sidebar.evaluate((el) => el.getBoundingClientRect().left)).toBe(0);
}
async function state(page: Page, id: string, value: string) {
  await expect(dot(page, id)).toHaveClass(`coding-dot ${value}`);
}
async function snapshot(page: Page, id: string, active: boolean, reply_ids: string[]) {
  await page.request.post("/__fixture/status", { data: { [id]: { active, reply_ids } } });
}

test.beforeEach(async ({ page, request }) => {
  await request.post("/__fixture/reset");
  await page.addInitScript(() => localStorage.setItem("covalent.coding-reply-read.reply-idle", "1"));
});

test("four states and active → unseen → faint, including reload and next session", async ({ page }, testInfo) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/");
  await showSidebar(page);
  await state(page, "active", "active");
  await state(page, "unread", "unread");
  await state(page, "idle", "idle");
  await state(page, "stopped", "idle");
  await expect(dot(page, "never")).toHaveCount(0);
  await expect(dot(page, "active")).toHaveCSS("animation-name", "coding-pulse");
  await expect(dot(page, "active")).toHaveCSS("animation-duration", "1.8s");
  const before = await dot(page, "active").evaluate((el) => getComputedStyle(el).opacity);
  await expect.poll(() => dot(page, "active").evaluate((el) => getComputedStyle(el).opacity)).not.toBe(before);
  await expect(dot(page, "unread")).toHaveCSS("animation-name", "none");
  await expect(dot(page, "idle")).toHaveCSS("animation-name", "none");
  for (const id of ["unread", "idle"]) {
    const colors = await dot(page, id).evaluate((el) => {
      const css = getComputedStyle(el);
      const probe = document.createElement("span");
      probe.style.color = el.classList.contains("idle") ? "var(--faint)" : "var(--accent)";
      el.append(probe);
      const expected = getComputedStyle(probe).color;
      probe.remove();
      return { color: css.color, background: css.backgroundColor, expected, radius: css.borderRadius, width: css.width, height: css.height };
    });
    expect(colors).toMatchObject({ color: colors.expected, background: colors.expected, radius: "50%", width: "7px", height: "7px" });
  }
  await page.screenshot({ path: testInfo.outputPath("four-states.png") });

  // Completion invalidates the snapshot over a real EventSource connection.
  await snapshot(page, "active", false, ["reply-active"]);
  await state(page, "active", "unread");
  await page.screenshot({ path: testInfo.outputPath("completed-unseen.png") });
  await row(page, "active").getByRole("link").click();
  await expect(page.getByRole("button", { name: "View coding reply" })).toBeVisible();
  await state(page, "active", "unread"); // Opening the thread is not a read receipt.
  await page.getByRole("button", { name: "View coding reply" }).click();
  await expect(page.getByRole("dialog")).toContainText("Full coding reply for reply-active.");
  // The real reply visibility observer writes the existing browser-local read receipt.
  await expect.poll(() => page.evaluate(() => localStorage.getItem("covalent.coding-reply-read.reply-active"))).toBe("1");
  await state(page, "active", "idle");
  await page.getByRole("button", { name: "Close coding reply" }).click();
  await showSidebar(page);
  await expect(row(page, "active").getByRole("link")).toHaveAccessibleName("active thread: No coding in progress; all replies seen");
  await page.screenshot({ path: testInfo.outputPath("seen-faint.png") });
  await page.reload();
  await showSidebar(page);
  await state(page, "active", "idle");
  await state(page, "unread", "unread");
  await expect(dot(page, "never")).toHaveCount(0);
  await snapshot(page, "active", true, ["reply-active"]);
  await state(page, "active", "active");
  await snapshot(page, "active", false, ["reply-active"]);
  await state(page, "active", "idle");
  await snapshot(page, "never", true, []);
  await state(page, "never", "active");
  await snapshot(page, "never", false, []);
  await state(page, "never", "idle");
  expect(errors).toEqual([]);
});

test("active wins over unseen; every linked reply must be viewed; failed fetch stays unseen", async ({ page }) => {
  await page.goto("/");
  await showSidebar(page);
  await snapshot(page, "active", true, ["reply-one", "reply-two"]);
  await state(page, "active", "active");
  await row(page, "active").getByRole("link").click();
  await page.getByRole("button", { name: "View coding reply" }).first().click();
  await expect.poll(() => page.evaluate(() => localStorage.getItem("covalent.coding-reply-read.reply-one"))).toBe("1");
  await state(page, "active", "active");
  await page.getByRole("button", { name: "Close coding reply" }).click();
  await snapshot(page, "active", false, ["reply-one", "reply-two"]);
  await state(page, "active", "unread");
  await page.getByRole("button", { name: "View coding reply" }).nth(1).click();
  await state(page, "active", "idle");
  await page.getByRole("button", { name: "Close coding reply" }).click();
  await snapshot(page, "unread", false, ["failed-reply"]);
  await showSidebar(page);
  await row(page, "unread").getByRole("link").click();
  await page.getByRole("button", { name: "View coding reply" }).click();
  await expect(page.getByRole("alert")).toHaveText("Reply unavailable");
  await state(page, "unread", "unread");
  expect(await page.evaluate(() => localStorage.getItem("covalent.coding-reply-read.failed-reply"))).toBeNull();
});

test("reduced motion keeps active outlined and the two inactive circles static", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/");
  await showSidebar(page);
  await state(page, "active", "active");
  await expect(dot(page, "active")).toHaveCSS("animation-name", "none");
  await expect(dot(page, "active")).toHaveCSS("border-top-style", "solid");
  await expect(dot(page, "unread")).toHaveCSS("animation-name", "none");
  await expect(dot(page, "idle")).toHaveCSS("animation-name", "none");
});

test("Laptop collapse preserves status updates, read receipts, and the draft", async ({ page }, testInfo) => {
  test.skip(testInfo.project.name === "mobile", "Laptop-only integration; Phone drawer has separate coverage");
  await page.goto("/");
  await showSidebar(page);
  await row(page, "unread").getByRole("link").click();
  const sidebar = page.locator("#chat-sidebar");
  const draft = page.getByRole("textbox", { name: "Message", exact: true });
  await draft.fill("Keep this draft while session updates arrive.");
  await snapshot(page, "unread", true, ["reply-unread"]);
  await state(page, "unread", "active");
  await page.getByRole("button", { name: "Collapse sidebar", exact: true }).click();
  await expect(sidebar).toBeHidden();
  await expect.poll(() => page.locator("main").evaluate((el) => el.getBoundingClientRect().width)).toBe(1280);
  // A completion received while hidden must be reflected immediately on reopening.
  await snapshot(page, "unread", false, ["reply-unread"]);
  await state(page, "unread", "unread");
  await showSidebar(page);
  await expect(dot(page, "unread")).toBeVisible();
  await state(page, "unread", "unread");
  await expect.poll(() => page.locator("main").evaluate((el) => el.getBoundingClientRect().width)).toBe(1020);
  await expect(draft).toHaveValue("Keep this draft while session updates arrive.");
  await page.screenshot({ path: testInfo.outputPath("reopened-unseen.png") });

  // Mark the actual reply seen with the sidebar hidden, then reopen to the faint dot.
  await page.getByRole("button", { name: "Collapse sidebar", exact: true }).click();
  await page.getByRole("button", { name: "View coding reply" }).click();
  await expect.poll(() => page.evaluate(() => localStorage.getItem("covalent.coding-reply-read.reply-unread"))).toBe("1");
  await state(page, "unread", "idle");
  await page.getByRole("button", { name: "Close coding reply" }).click();
  await expect(sidebar).toBeHidden();
  await showSidebar(page);
  await state(page, "unread", "idle");
  await expect(dot(page, "unread")).toBeVisible();
  await expect(dot(page, "unread")).toHaveCSS("animation-name", "none");
  await expect(draft).toHaveValue("Keep this draft while session updates arrive.");
  await page.screenshot({ path: testInfo.outputPath("reopened-faint.png") });
  await snapshot(page, "unread", true, ["reply-unread"]);
  await state(page, "unread", "active");
  await expect(dot(page, "unread")).toHaveCSS("animation-name", "coding-pulse");
});
