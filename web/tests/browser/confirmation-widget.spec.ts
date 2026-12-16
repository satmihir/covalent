import {
  answered, askLive, chat, composer, connection, deferred, emit, expect, group, message,
  openChat, test, widget, WIDGET,
} from "./confirmation-fixtures";

for (const value of ["yes", "no"] as const) {
  test(`${value} uses only the confirmation endpoint and preserves an unrelated draft and attachment`, async ({ page, fixture }, testInfo) => {
    await openChat(page);
    const question = group(page);
    const label = value === "yes" ? "Yes" : "No";
    await expect(question.getByRole("button", { name: label, exact: true })).toBeEnabled();
    await composer(page).fill("Keep this unrelated draft.");
    await page.locator('.composer input[type="file"]').setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("notes") });
    await expect(page.getByRole("button", { name: "Remove notes.txt" })).toBeVisible();
    await page.screenshot({ path: testInfo.outputPath("confirmation-pending.png"), fullPage: true });
    if (testInfo.project.use.hasTouch) await question.getByRole("button", { name: label, exact: true }).tap();
    else await question.getByRole("button", { name: label, exact: true }).click();
    await expect(question.getByRole("status")).toHaveText(`Answered ${label}`);
    expect(fixture.posts).toHaveLength(1);
    expect(fixture.posts[0]).toEqual({
      path: `/api/chats/${chat.id}/widgets/${WIDGET}/responses`,
      body: { request_id: expect.any(String), value },
    });
    expect(String(fixture.posts[0].body.request_id).length).toBeGreaterThan(0);
    expect(fixture.uploads).toEqual([]);
    await expect(composer(page)).toHaveValue("Keep this unrelated draft.");
    await expect(page.getByRole("button", { name: "Remove notes.txt" })).toBeVisible();
    await expect(page.locator(".row.user")).toHaveCount(0);
    await expect(page.locator(".user-actions").getByRole("button", { name: "Copy", exact: true })).toHaveCount(0);
    await expect(question.getByRole("button", { name: label, exact: true })).toHaveAttribute("aria-pressed", "true");
    await expect(question.getByRole("button", { name: value === "yes" ? "No" : "Yes", exact: true })).toHaveAttribute("aria-pressed", "false");
    await page.screenshot({ path: testInfo.outputPath("confirmation-answered.png"), fullPage: true });

    // The next normal action still sends the preserved draft and uploads its file.
    await page.getByRole("button", { name: "Send message", exact: true }).click();
    await expect(composer(page)).toHaveValue("");
    await expect.poll(() => fixture.posts.length).toBe(2);
    expect(fixture.uploads).toHaveLength(1);
    expect(fixture.posts[1].path).toBe(`/api/chats/${chat.id}/messages`);
    expect(fixture.posts[1].body).toMatchObject({ text: "Keep this unrelated draft.", attachments: ["notes.txt"] });
    expect(fixture.posts[1].body).not.toHaveProperty("confirmation_id");
    await expect(question.getByRole("status")).toHaveText(`Answered ${label}`);
    await page.reload();
    await expect(question.getByRole("status")).toHaveText(`Answered ${label}`);
    await expect(question.getByRole("button", { name: label, exact: true })).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".row.user")).toHaveCount(1);
    await expect(page.locator(".row.user .bubble")).toHaveText("Keep this unrelated draft.");
    expect(fixture.posts).toHaveLength(2);
  });
}

test("rapid duplicate activation dispatches once and waits for authoritative resolution", async ({ page, fixture }) => {
  const release = deferred();
  fixture.response = async (route, posted) => { await release.promise; await fixture.admit(route, posted); };
  await openChat(page);
  const question = group(page);
  const yes = question.getByRole("button", { name: "Yes", exact: true });
  await expect(yes).toBeEnabled();
  // A single JS task challenges the synchronous dispatch guard before a React render.
  await yes.evaluate((button: HTMLButtonElement) => { button.click(); button.click(); button.click(); });
  await expect.poll(() => fixture.posts.length).toBe(1);
  await expect(yes).toBeDisabled();
  await expect(question.getByRole("button", { name: "No", exact: true })).toBeDisabled();
  await expect(question.getByRole("status")).toHaveText("Sending answer…");
  await expect(question.getByText("Answered Yes", { exact: true })).toHaveCount(0);
  release.resolve();
  await expect(question.getByRole("status")).toHaveText("Answered Yes");
  expect(fixture.posts).toHaveLength(1);
});

for (const [text, label] of [["YES!", "Yes"], ["No.", "No"]]) {
  test(`typed ${text} binds to the question and Enter sends the composer, not a button`, async ({ page, fixture }) => {
    await openChat(page);
    await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
    await composer(page).fill(text);
    await composer(page).press("Enter");
    await expect(group(page).getByRole("status")).toHaveText(`Answered ${label}`);
    expect(fixture.posts).toHaveLength(1);
    expect(fixture.posts[0].path).toBe(`/api/chats/${chat.id}/messages`);
    expect(fixture.posts[0].body).toMatchObject({ text, spoken: false, attachments: [], confirmation_id: WIDGET });
    await expect(composer(page)).toHaveValue("");
    await expect(page.locator(".row.user")).toHaveCount(0);
    await page.reload();
    await expect(group(page).getByRole("status")).toHaveText(`Answered ${label}`);
    await expect(page.locator(".row.user")).toHaveCount(0);
    expect(fixture.posts).toHaveLength(1);
  });
}

test("ambiguous text is an ordinary message, not a confirmation answer", async ({ page, fixture }) => {
  await openChat(page);
  await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
  await composer(page).fill("yes, but not yet");
  await composer(page).press("Enter");
  await expect.poll(() => fixture.posts.length).toBe(1);
  expect(fixture.posts[0].path).toBe(`/api/chats/${chat.id}/messages`);
  expect(fixture.posts[0].body).not.toHaveProperty("confirmation_id");
  await expect(group(page).getByRole("status")).toHaveText("This question is no longer active.");
});

test("a typed answer with an attachment is an ordinary message", async ({ page, fixture }) => {
  await openChat(page);
  await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
  await composer(page).fill("yes");
  await page.locator('.composer input[type="file"]').setInputFiles({ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("notes") });
  await composer(page).press("Enter");
  await expect.poll(() => fixture.posts.length).toBe(1);
  expect(fixture.posts[0].body).toMatchObject({ text: "yes", attachments: ["notes.txt"] });
  expect(fixture.posts[0].body).not.toHaveProperty("confirmation_id");
  await expect(group(page).getByRole("status")).toHaveText("This question is no longer active.");
});

test("an exact answer begun without a question sends explicit null", async ({ page, fixture }) => {
  fixture.messages = [message({ widget: undefined, text: "Hello." })];
  await openChat(page);
  await expect(page.getByText("Hello.", { exact: true })).toBeVisible();
  await composer(page).fill("yes");
  await composer(page).press("Enter");
  await expect.poll(() => fixture.posts.length).toBe(1);
  expect(fixture.posts[0].body).toHaveProperty("confirmation_id", null);
});

for (const startedWithQuestion of [true, false]) for (const answer of ["yes", "\u0085Yes"]) {
  test(`a ${answer === "yes" ? "plain" : "U+0085-prefixed"} draft begun ${startedWithQuestion ? "on an older question" : "without a question"} cannot silently answer a new one`, async ({ page, fixture }) => {
    if (!startedWithQuestion) fixture.messages = [message({ widget: undefined, text: "Hello." })];
    await openChat(page);
    if (startedWithQuestion) await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
    else await expect(page.getByText("Hello.", { exact: true })).toBeVisible();
    await composer(page).fill(answer);
    if (startedWithQuestion) {
      const stale = message({ widget: widget({ state: "stale", revision: 2, reason: "superseded" }) });
      fixture.messages = [stale];
      await emit(page, { type: "message", message: stale });
    }
    const nextPrompt = "Would you like a much longer explanation instead?";
    const next = message({ id: "reply-18", text: `${nextPrompt}\n\nReply Yes or No.`, widget: widget({ id: "confirm-18", prompt: nextPrompt }) });
    fixture.messages = [...fixture.messages, next];
    await emit(page, { type: "message", message: next });
    await expect(group(page, nextPrompt)).toBeVisible();
    await composer(page).press("Enter");
    await expect(page.getByRole("status").filter({ hasText: "The question changed. Review it before sending this answer." })).toBeVisible();
    expect(fixture.posts).toEqual([]);
    await expect(composer(page)).toHaveValue(answer);
    await page.getByRole("button", { name: "Review current question", exact: true }).click();
    await expect(composer(page)).toHaveValue(answer);
    await page.getByRole("button", { name: "Send message", exact: true }).click();
    await expect(group(page, nextPrompt).getByRole("status")).toHaveText("Answered Yes");
    expect(fixture.posts).toHaveLength(1);
    expect(fixture.posts[0].body).toHaveProperty("confirmation_id", "confirm-18");
    await expect(composer(page)).toHaveValue("");
  });
}

test("unknown and malformed widgets render readable fallback text without controls", async ({ page, fixture }) => {
  const malformed: unknown[] = [
    { ...widget(), type: "approval" }, { ...widget(), version: 2 }, { ...widget(), revision: 0 },
    { ...widget(), prompt: "" }, { ...widget(), state: "approved" },
    { ...widget(), state: "resolved", response: null },
    { ...widget(), state: "pending", response: { request_id: "r", value: "maybe", source: "button", user_message_id: null, reply_message_id: null } },
    null,
  ];
  fixture.messages = malformed.map((metadata, i) => message({ id: `malformed-${i}`, text: `Fallback question ${i}. Reply Yes or No.`, widget: metadata }));
  await openChat(page);
  for (let i = 0; i < malformed.length; i++) await expect(page.getByText(`Fallback question ${i}. Reply Yes or No.`, { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: /^(Yes|No|Allow|Deny)$/ })).toHaveCount(0);
  expect(fixture.posts).toEqual([]);
});

test("the validated prompt is inert plain text, not Markdown, HTML, or approval controls", async ({ page, fixture }) => {
  const prompt = "Use **bold** and <img src=x onerror=alert(1)>?\nhttps://example.com/approve";
  fixture.messages = [message({ text: `${prompt}\n\nReply Yes or No.`, widget: widget({ prompt }) })];
  await openChat(page);
  const question = group(page, prompt);
  await expect(question).toBeVisible();
  await expect(question.locator("strong, img, a")).toHaveCount(0);
  await expect(question.getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
  await expect(page.getByRole("button", { name: /^(Allow|Deny)$/ })).toHaveCount(0);
  expect(fixture.posts).toEqual([]);
});

test("old snapshots and repeated events cannot resurrect an answered question; reload never dispatches", async ({ page, fixture }) => {
  await openChat(page);
  await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
  fixture.messages.push(message({ id: "snapshot-marker", role: "notice", text: "Older snapshot arrived.", widget: undefined }));
  const gate = { arrived: deferred(), release: deferred() };
  fixture.nextSnapshot = gate;
  await emit(page, { type: "lagged" });
  await gate.arrived.promise;
  const resolved = answered();
  fixture.messages = [resolved];
  await emit(page, { type: "message", message: resolved });
  await emit(page, { type: "message", message: resolved });
  await expect(group(page).getByRole("status")).toHaveText("Answered Yes");
  gate.release.resolve();
  await expect(page.getByText("Older snapshot arrived.", { exact: true })).toBeVisible();
  await emit(page, { type: "message", message: message() });
  await expect(group(page).getByRole("status")).toHaveText("Answered Yes");
  await page.reload();
  await expect(group(page).getByRole("status")).toHaveText("Answered Yes");
  await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeDisabled();
  expect(fixture.posts).toEqual([]);
});

for (const state of ["stale", "unresolved"] as const) {
  test(`${state} stays noninteractive across reload`, async ({ page, fixture }) => {
    fixture.messages = [message({ widget: widget({ state, revision: 4,
      reason: state === "stale" ? "superseded" : "admission_unknown",
      response: state === "stale" ? null : { request_id: "uncertain-1", value: "no", source: "button", user_message_id: null, reply_message_id: null },
    }) })];
    await openChat(page);
    const status = state === "stale" ? "This question is no longer active." : "Your answer may have been sent. Check the conversation before trying again.";
    await expect(group(page).getByRole("status")).toHaveText(status);
    await page.reload();
    await expect(group(page).getByRole("status")).toHaveText(status);
    await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeDisabled();
    await expect(group(page).getByRole("button", { name: "No", exact: true })).toBeDisabled();
    expect(fixture.posts).toEqual([]);
  });
}

test("disconnect disables controls until reconnect's authoritative GET finishes", async ({ page, fixture }) => {
  await openChat(page);
  const yes = group(page).getByRole("button", { name: "Yes", exact: true });
  await expect(yes).toBeEnabled();
  await connection(page, "disconnect");
  await expect(yes).toBeDisabled();
  const gate = { arrived: deferred(), release: deferred() };
  fixture.nextSnapshot = gate;
  await connection(page, "open");
  await gate.arrived.promise;
  await expect(yes).toBeDisabled();
  gate.release.resolve();
  await expect(yes).toBeEnabled();
  expect(fixture.posts).toEqual([]);
});

for (const from of ["new", "open"] as const) {
  test(`a question arriving in ${from === "new" ? "a new" : "an open"} chat can be answered without a reload`, async ({ page, fixture }) => {
    await askLive(page, fixture, from, message());
    await group(page).getByRole("button", { name: "Yes", exact: true }).click();
    await expect(group(page).getByRole("status")).toHaveText("Answered Yes");
    expect(fixture.posts[1].path).toBe(`/api/chats/${chat.id}/widgets/${WIDGET}/responses`);
    // Keep main's live/new-chat readiness fix and this branch's receipt-backed presentation together.
    await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".row.user .bubble")).toHaveText("Ask me something.");
    await page.reload();
    await expect(group(page).getByRole("status")).toHaveText("Answered Yes");
    await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".row.user .bubble")).toHaveText("Ask me something.");
    expect(fixture.posts).toHaveLength(2);
  });
}

for (const blocked of ["archived", "busy"] as const) {
  test(`${blocked} chats cannot dispatch a pending widget`, async ({ page, fixture }) => {
    if (blocked === "archived") fixture.chat.archived_at_ms = chat.updated_at_ms + 1;
    else fixture.messages.push(message({ id: "running-reply", text: "", status: "pending", widget: undefined }));
    await openChat(page);
    await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeDisabled();
    await expect(group(page).getByRole("button", { name: "No", exact: true })).toBeDisabled();
    expect(fixture.posts).toEqual([]);
  });
}

test("native voice mode disables taps without requesting microphone access", async ({ page, fixture }) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, "webkit", { value: { messageHandlers: { covalent: { postMessage() {} } } } });
  });
  fixture.voice = true;
  await openChat(page);
  const question = group(page);
  await expect(question.getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
  await page.getByRole("button", { name: "Start voice mode", exact: true }).click();
  await expect(question.getByRole("button", { name: "Yes", exact: true })).toBeDisabled();
  await expect(question.getByRole("button", { name: "No", exact: true })).toBeDisabled();
  await expect(question.getByRole("status")).toContainText("voice mode");
  expect(fixture.posts).toEqual([]);
});

for (const key of ["Enter", "Space"]) {
  test(`native buttons support Tab, Shift+Tab, and ${key} with 44px targets`, async ({ page, fixture }) => {
    await openChat(page);
    const question = group(page);
    const yes = question.getByRole("button", { name: "Yes", exact: true });
    const no = question.getByRole("button", { name: "No", exact: true });
    await expect(yes).toBeEnabled();
    for (const button of [yes, no]) {
      await expect(button).toHaveAttribute("type", "button");
      expect(await button.evaluate((el) => el.tagName)).toBe("BUTTON");
      const box = await button.boundingBox();
      expect(box!.width).toBeGreaterThanOrEqual(44);
      expect(box!.height).toBeGreaterThanOrEqual(44);
      await expect(button).not.toBeFocused();
    }
    await yes.focus();
    await page.keyboard.press("Tab");
    await expect(no).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(yes).toBeFocused();
    await page.keyboard.press(key);
    await expect(question.getByRole("status")).toHaveText("Answered Yes");
    await expect(question.getByRole("status")).toBeFocused();
    expect(fixture.posts).toHaveLength(1);
  });
}

test("an unsupported endpoint never falls back to an unbound Yes message", async ({ page, fixture }) => {
  fixture.response = (route) => route.fulfill({ status: 404, json: { error: "not_found", message: "This server does not support confirmation responses." } });
  await openChat(page);
  await group(page).getByRole("button", { name: "Yes", exact: true }).click();
  await expect(group(page).locator(".confirmation-error")).toBeVisible();
  const errorId = await group(page).locator(".confirmation-error").getAttribute("id");
  await expect(group(page).getByRole("group")).toHaveAttribute("aria-describedby", new RegExp(errorId!));
  await expect(group(page).getByText("Answered Yes", { exact: true })).toHaveCount(0);
  expect(fixture.posts).toHaveLength(1);
  expect(fixture.posts[0].path).toBe(`/api/chats/${chat.id}/widgets/${WIDGET}/responses`);
});

test("an uncertain response waits for GET and only an explicit retry reuses the same request", async ({ page, fixture }) => {
  await openChat(page);
  const question = group(page);
  await expect(question.getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
  const gate = { arrived: deferred(), release: deferred() };
  fixture.nextSnapshot = gate;
  fixture.response = async (route, posted) => {
    if (fixture.posts.length === 1) await route.abort("failed");
    else await fixture.admit(route, posted);
  };
  await question.getByRole("button", { name: "Yes", exact: true }).click();
  await gate.arrived.promise;
  await expect(question.getByRole("button", { name: "Yes", exact: true })).toBeDisabled();
  await expect(question.getByRole("button", { name: "No", exact: true })).toBeDisabled();
  await expect(question.getByRole("button", { name: "Retry same answer", exact: true })).toHaveCount(0);
  expect(fixture.posts).toHaveLength(1);
  gate.release.resolve();
  await expect(question.getByRole("button", { name: "Retry same answer", exact: true })).toBeEnabled();
  expect(fixture.posts).toHaveLength(1);
  await question.getByRole("button", { name: "Retry same answer", exact: true }).click();
  await expect(question.getByRole("status")).toHaveText("Answered Yes");
  expect(fixture.posts).toHaveLength(2);
  expect(fixture.posts[1]).toEqual(fixture.posts[0]);
});

test("conflicting payloads at one revision fail closed and request a fresh snapshot", async ({ page, fixture }) => {
  await openChat(page);
  const yes = group(page).getByRole("button", { name: "Yes", exact: true });
  await expect(yes).toBeEnabled();
  const before = fixture.snapshots;
  await emit(page, { type: "message", message: message({ widget: widget({ state: "stale", reason: "superseded" }) }) });
  await expect(yes).toBeDisabled();
  await expect.poll(() => fixture.snapshots).toBeGreaterThan(before);
  await expect(group(page).getByRole("status")).toContainText("could not be synchronized");
  expect(fixture.posts).toEqual([]);
});


test("a lost typed-answer response retains its target and request ID on replay", async ({ page, fixture }) => {
  fixture.response = async (route, posted) => {
    const requestId = String(posted.body.request_id);
    if (fixture.posts.length === 1) {
      fixture.messages = [answered("yes", requestId, "text"),
        message({ id: requestId, role: "user", text: "Yes", widget: undefined,
          confirmation_response: { widget_id: WIDGET, value: "yes", source: "text" } }),
        message({ id: `reply:${requestId}`, text: "Got it.", widget: undefined })];
      await route.abort("failed");
    } else await route.fulfill({ json: { messages: fixture.messages } });
  };
  await openChat(page);
  await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
  await composer(page).fill("Yes");
  await composer(page).press("Enter");
  await expect(group(page).getByRole("status")).toHaveText("Answered Yes");
  await expect(composer(page)).toHaveValue("Yes");
  await expect(page.getByRole("button", { name: "Send message", exact: true })).toBeEnabled();
  await composer(page).press("Enter");
  await expect(composer(page)).toHaveValue("");
  expect(fixture.posts).toHaveLength(2);
  expect(fixture.posts[1]).toEqual(fixture.posts[0]);
  await expect(page.locator(".row.user")).toHaveCount(0);
});

test("a failed confirmation continuation has no fresh-message Retry action", async ({ page, fixture }) => {
  await openChat(page);
  await group(page).getByRole("button", { name: "Yes", exact: true }).click();
  await expect(group(page).getByRole("status")).toHaveText("Answered Yes");
  const continuation = fixture.messages.at(-1)!;
  const failed = { ...continuation, status: "failed" as const, reason: "The continuation failed.", text: "" };
  fixture.messages = [...fixture.messages.slice(0, -1), failed];
  await emit(page, { type: "message", message: failed });
  await expect(page.getByText("The continuation failed.", { exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "Retry", exact: true })).toHaveCount(0);
  expect(fixture.posts).toHaveLength(1);
});


test("U+FEFF is preserved as ordinary text even when its draft predates a newer question", async ({ page, fixture }) => {
  await openChat(page);
  await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
  await composer(page).fill("\ufeffYes\ufeff");
  const stale = message({ widget: widget({ state: "stale", revision: 2, reason: "superseded" }) });
  const nextPrompt = "Would you like a different proposal?";
  const next = message({ id: "reply-18", text: `${nextPrompt}\n\nReply Yes or No.`, widget: widget({ id: "confirm-18", prompt: nextPrompt }) });
  fixture.messages = [stale, next];
  await emit(page, { type: "message", message: stale });
  await emit(page, { type: "message", message: next });
  await expect(group(page, nextPrompt)).toBeVisible();
  await expect(page.getByRole("button", { name: "Review current question", exact: true })).toHaveCount(0);
  await composer(page).press("Enter");
  await expect.poll(() => fixture.posts.length).toBe(1);
  expect(fixture.posts[0].body).toHaveProperty("text", "\ufeffYes\ufeff");
  expect(fixture.posts[0].body).not.toHaveProperty("confirmation_id");
  expect(fixture.posts[0].path).toBe(`/api/chats/${chat.id}/messages`);
  await expect(group(page, nextPrompt).getByRole("status")).toHaveText("This question is no longer active.");
  await expect(composer(page)).toHaveValue("");
});
