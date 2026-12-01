import { defineConfig } from "@playwright/test";

// Use Playwright's pinned Chromium by default, or an explicitly supplied local browser.
const executablePath = process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;

export default defineConfig({
  testDir: "./tests/browser",
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  retries: process.env.CI ? 2 : 0,
  workers: process.env.CI ? 2 : undefined,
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
      testMatch: ["laptop-sidebar.spec.ts", "sidebar-baseline.spec.ts"],
      use: { viewport: { width: 1280, height: 800 } },
    },
    {
      name: "Desktop",
      testMatch: "sidebar-baseline.spec.ts",
      use: { viewport: { width: 1920, height: 1080 } },
    },
    {
      name: "Phone",
      testMatch: "sidebar-baseline.spec.ts",
      use: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true },
    },
  ],
  webServer: {
    command: "npm run dev -- --host 127.0.0.1 --port 5178 --strictPort",
    url: "http://127.0.0.1:5178",
    // Never attach these tests to an existing app/server with unknown state.
    reuseExistingServer: false,
  },
});
