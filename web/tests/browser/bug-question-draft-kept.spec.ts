import { chat, expect, message, openChat, test, widget } from "./confirmation-fixtures";

test("a partially completed question survives navigating to a new chat and back", async ({ page, fixture }) => {
  fixture.messages = [message({ text: "Choose a color and add a note.", widget: widget({
    type: "widget", id: "question-1", prompt: "Choose a color and add a note.",
    spec: { spoken: "Choose a color and add a note.", components: [
      { type: "single_choice", id: "color", label: "Color", options: [
        { value: "red", label: "Red" }, { value: "blue", label: "Blue" },
      ] },
      { type: "text_input", id: "note", label: "Note" },
    ] },
  }) })];
  await openChat(page);
  const form = page.locator(".widget-form");
  await expect(form.getByRole("radio", { name: "Blue" })).toBeEnabled();
  await form.getByRole("radio", { name: "Blue" }).check();
  await form.getByRole("textbox", { name: /^Note/ }).fill("Important unfinished answer");
  if (page.viewportSize()!.width <= 768) {
    await page.locator(".topbar").getByRole("button", { name: "New chat" }).click();
  } else {
    await page.locator("#chat-sidebar").getByRole("button", { name: "New chat" }).click();
  }
  await expect(page).toHaveURL("/");
  await page.goBack();
  await expect(page).toHaveURL(`/c/${chat.id}`);
  await expect(form.getByRole("textbox", { name: /^Note/ })).toHaveValue("Important unfinished answer");
  await expect(form.getByRole("radio", { name: "Blue" })).toBeChecked();
  await form.getByRole("button", { name: "Submit answers" }).click();
  await expect.poll(() => fixture.posts.length).toBe(1);
  expect(fixture.posts[0].body.value).toEqual({ color: "blue", note: "Important unfinished answer" });
});
