import type { Model } from "../../src/api";
import { existingChat, expect, test } from "./fixtures";

const efforts = ["low", "medium", "high", "xhigh", "max"];
const claude = [
  { id: "claude-opus-5-6", family: "Opus" },
  { id: "claude-sonnet-5-6", family: "Sonnet" },
];

test("forwards every Claude 5.6 picker choice to the chat model API", async ({ page }) => {
  const models: Model[] = [
    { id: "test-model", provider: "test", family: "Test", version: "1", efforts: ["medium"], effort: "medium", note: "" },
    ...claude.map((model) => ({ ...model, provider: "anthropic", version: "5.6", efforts, effort: "medium", note: "" })),
  ];
  await page.route("**/api/models", (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    return route.fulfill({ json: { models, default: "test-model", default_effort: "medium" } });
  });
  const modelUrl = `**/api/chats/${existingChat.id}/model`;
  await page.route(modelUrl, (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const { model, effort } = route.request().postDataJSON();
    return route.fulfill({ json: { chat: { ...existingChat, model, effort } } });
  });

  await page.goto("/");
  const picker = page.getByTitle("Choose a model", { exact: true });
  await expect(picker).toHaveAccessibleName("Test 1 · medium");
  await page.getByRole("link", { name: existingChat.title! }).click();
  await expect(page).toHaveURL(`/c/${existingChat.id}`);
  const dialog = page.getByRole("dialog", { name: "Models" });

  for (const { id, family } of claude) {
    for (const effort of efforts) {
      await test.step(`${family} 5.6 · ${effort}`, async () => {
        await picker.click();
        await dialog.getByRole("tab", { name: "Anthropic", exact: true }).click();
        const cell = dialog.getByRole("button", { name: `${family} 5.6, ${effort} effort`, exact: true });
        const [request] = await Promise.all([page.waitForRequest(modelUrl), cell.click()]);
        expect(request.method()).toBe("POST");
        expect(request.postDataJSON()).toEqual({ model: id, effort });
        await expect(picker).toHaveAccessibleName(`${family} 5.6 · ${effort}`);
      });
    }
  }
});
