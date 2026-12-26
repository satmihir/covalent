import { defineConfig, devices } from "@playwright/test";

// Use Playwright's pinned Chromium by default, or an explicitly supplied local browser.
const executablePath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
const statusProject = (name: string, device: string, colorScheme: "light" | "dark") => ({
  name,
  testMatch: "**/thread-status.spec.ts",
  use: { ...devices[device], colorScheme, baseURL: "http://127.0.0.1:5187" },
});

export default defineConfig({
  testDir: "./tests",
  // Status tests mutate a shared HTTP/SSE fixture; keep them isolated and serial.
  fullyParallel: false,
  workers: 1,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 2 : 0,
  reporter: [["list"], ["html", { open: "never" }]],
  use: {
    baseURL: "http://127.0.0.1:5178",
    browserName: "chromium",
    launchOptions: executablePath ? { executablePath } : {},
    serviceWorkers: "block",
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  projects: [
    {
      name: "Laptop",
      testMatch: ["**/browser/sidebar-toggle.spec.ts", "**/browser/sidebar-baseline.spec.ts", "**/browser/mcp-disclosure.spec.ts", "**/browser/mcp-consent.spec.ts", "**/browser/model-picker.spec.ts", "**/browser/connections.spec.ts", "**/browser/memory.spec.ts", "**/browser/tool-images.spec.ts"],
      use: { viewport: { width: 1280, height: 800 } },
    },
    {
      name: "Desktop",
      testMatch: ["**/browser/sidebar-toggle.spec.ts", "**/browser/sidebar-baseline.spec.ts"],
      use: { viewport: { width: 1920, height: 1080 } },
    },
    {
      name: "Phone",
      testMatch: ["**/browser/sidebar-baseline.spec.ts", "**/browser/mcp-disclosure.spec.ts", "**/browser/mcp-consent.spec.ts", "**/browser/connections.spec.ts", "**/browser/memory.spec.ts", "**/browser/tool-images.spec.ts"],
      use: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true },
    },
    {
      name: "bugs",
      testMatch: "**/browser/bug-*.spec.ts",
      timeout: 45_000,
      use: { viewport: { width: 1280, height: 800 } },
    },
    statusProject("desktop-light", "Desktop Chrome", "light"),
    statusProject("desktop-dark", "Desktop Chrome", "dark"),
    statusProject("mobile", "Pixel 7", "light"),
    {
      name: "session-desktop-light",
      testMatch: "**/browser/session-view.spec.ts",
      use: { viewport: { width: 1280, height: 800 }, colorScheme: "light" },
    },
    {
      name: "session-phone-dark",
      testMatch: "**/browser/session-view.spec.ts",
      use: { ...devices["Pixel 7"], colorScheme: "dark" },
    },
    {
      name: "confirmation-desktop-light",
      testMatch: "**/browser/confirmation-widget.spec.ts",
      use: { viewport: { width: 1280, height: 800 }, colorScheme: "light" },
    },
    {
      name: "confirmation-phone-dark",
      testMatch: "**/browser/confirmation-widget.spec.ts",
      use: { ...devices["Pixel 7"], colorScheme: "dark" },
    },
    {
      name: "widget-desktop-light",
      testMatch: ["**/browser/generic-widget.spec.ts", "**/browser/native-widget.spec.ts"],
      use: { viewport: { width: 1280, height: 800 }, colorScheme: "light" },
    },
    {
      name: "widget-phone-dark",
      testMatch: ["**/browser/generic-widget.spec.ts", "**/browser/native-widget.spec.ts"],
      use: { ...devices["Pixel 7"], colorScheme: "dark" },
    },
    {
      name: "job-desktop-light",
      testMatch: "**/browser/job-card.spec.ts",
      use: { viewport: { width: 1280, height: 800 }, colorScheme: "light" },
    },
    {
      name: "job-phone-dark",
      testMatch: "**/browser/job-card.spec.ts",
      use: { ...devices["Pixel 7"], colorScheme: "dark" },
    },
    {
      name: "handed-off",
      testMatch: ["charts", "job-page", "navigation", "reach", "work-page", "handed-off-*", "iphone-notify", "dictate-outside-chat"].map(name => `**/browser/${name}.spec.ts`),
      use: { viewport: { width: 1280, height: 860 } },
    },
    // Opt-in Linux WebKit coverage complements Chromium bridge simulation.
    // Still not an installed iOS app, its cookie store, or background audio.
    ...(process.env.PLAYWRIGHT_WEBKIT === "1" ? [{
      name: "widget-webkit-phone",
      testMatch: ["**/browser/generic-widget.spec.ts", "**/browser/native-widget.spec.ts"],
      use: { ...devices["iPhone 13"], browserName: "webkit" as const, launchOptions: {}, colorScheme: "dark" as const },
    }] : []),
  ],
  webServer: [
    {
      command: "npm run dev -- --host 127.0.0.1 --port 5178 --strictPort",
      url: "http://127.0.0.1:5178",
      reuseExistingServer: false,
    },
    {
      command: "node tests/browser-server.mjs",
      url: "http://127.0.0.1:5187",
      reuseExistingServer: false,
    },
  ],
});
