# Browser tests

From `web/`:

```sh
npm ci
npx playwright install chromium
npm run test:browser
```

On Linux CI, `npx playwright install --with-deps chromium` also installs the browser's system dependencies. To use an existing Chromium/Chrome installation instead of Playwright's downloaded browser:

```sh
PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm run test:browser
```

Use `npm run test:browser -- --project=Laptop` for just the Laptop cases, or add `--headed` to watch. Reports are in `web/playwright-report/`; failed tests retain screenshots and traces in `web/test-results/`. Successful Laptop tests also save `laptop-*-expanded.png`, `laptop-*-collapsed.png`, and `laptop-*-reopened.png` under their `web/test-results/` test directories for conversation, empty-history, and open-files scenarios. Each capture logs actual browser geometry (including main-column width) and attaches it to the report. Both output directories are ignored by Git; rerunning tests regenerates this evidence.

The shared `test:browser` command builds the app and runs both the sidebar and [thread-status suites](../README.md). It retains the Laptop/Desktop/Phone projects and adds separately matched thread-status projects. Playwright starts a separate Vite server on `127.0.0.1:5178` with a strict port and never reuses a running server. The status suite uses its own production-build HTTP/SSE fixture server on `127.0.0.1:5187`; neither suite relies on the other suite's API fixtures. HTTP API calls, including the event stream, are fulfilled from local fixtures before navigation; unrecognized API calls fail the test instead of reaching the live backend. API WebSockets are blocked too. No Covalent server, credentials, microphone, or production data is needed.

The app has no screen-type selector or saved screen-type setting. The named Playwright browser profiles **simulate** the screen types using viewport sizes, not an in-app selection. The Laptop definition is an implementation assumption: browser widths **769–1440px inclusive** are Laptop, **1441px and up** are Desktop, and **768px and below** are Phone. The profiles use 1280×800, 1920×1080, and 390×844 respectively. Boundary tests verify 768/769 and 1440/1441, and the native-bridge test verifies that a native app never gains the browser-only Laptop toggle.

Coverage checks accessible expanded/control semantics; click, Enter, and Space; retained focus and button identity; hidden sidebar accessibility and Tab behavior; the exact 260px main-column expansion; preserved draft/conversation; empty history; chat navigation, files, personalization, and New chat after reopening; and layout transitions to Desktop/Phone and back. Returning from Desktop/Phone starts Laptop expanded, so resizing cannot hide a focused sidebar link. Browser isolation also resets the component-memory collapse preference between tests.
