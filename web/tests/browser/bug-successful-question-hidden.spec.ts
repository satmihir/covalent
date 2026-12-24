import { test, expect, message, openChat, group, PROMPT } from "./confirmation-fixtures";

test("the model's extra closing words remain visible beside the question", async ({ page, fixture }) => {
  fixture.messages = [message({ text: `The estimate is $42. Please choose below.\n\n${PROMPT}\n\nReply Yes or No.` })];
  await openChat(page);
  await expect(page.getByText("The estimate is $42. Please choose below.")).toBeVisible();
  await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
  await page.reload();
  await expect(page.getByText("The estimate is $42. Please choose below.")).toBeVisible();
  await expect(group(page).getByRole("button", { name: "Yes", exact: true })).toBeEnabled();
});
