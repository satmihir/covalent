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

Use `npm run test:browser -- --project=Laptop --project=Desktop --project=Phone` for just the sidebar suites, or add `--headed` to watch. Reports are in `web/playwright-report/`; failed tests retain screenshots and traces in `web/test-results/`. Successful Laptop and Desktop tests also save `sidebar-*-expanded.png`, `sidebar-*-collapsed.png`, and `sidebar-*-reopened.png` for conversation, empty-history, and open-files scenarios. Drawer tests save closed/open phone screenshots, including from the Phone profile. Every capture logs actual browser geometry (main/sidebar/files widths, sidebar position, control count and expanded state) and attaches it to the report. The test output directories distinguish browser/native-bridge cases. Both output directories are ignored by Git; rerunning tests regenerates this evidence.

The shared `test:browser` command builds the app and runs both the sidebar and [thread-status suites](../README.md). It retains the Laptop/Desktop/Phone projects and separately matched thread-status projects. Playwright starts a separate Vite server on `127.0.0.1:5178` with a strict port and never reuses a running server. The status suite uses its own production-build HTTP/SSE fixture server on `127.0.0.1:5187`; neither suite relies on the other suite's API fixtures. HTTP API calls, including the event stream, are fulfilled from local fixtures before navigation; unrecognized API calls fail the test instead of reaching the live backend. API WebSockets are blocked too. No Covalent server, credentials, microphone, or production data is needed.

## Layout and host coverage

The app has no screen-type selector or saved screen-type setting. Project names describe representative viewports, not feature gates: Laptop is 1280×800, Desktop is 1920×1080, and Phone is 390×844. The CSS drawer layout applies at **768px and below**; every larger width has a persistent sidebar with one accessible collapse/reopen control. There is no 1440px cutoff. The full reusable `sidebar-toggle.spec.ts` suite runs at both Laptop and Desktop sizes, using each viewport's width for geometry assertions. Boundary/resize cases exercise 768/769, 1280, 1440/1441, and 1920px. Playwright's viewport API uses whole CSS pixels; these cases do not claim fractional-viewport coverage.

Both sidebar suites run with and without a simulated `window.webkit.messageHandlers.covalent` bridge installed before application startup. This exercises the native-host code path at 769/1280/1440/1441/1920px and the mobile drawer, checking that it retains the same single web sidebar control rather than suppressing or duplicating it. The native host supplies voice controls, not a separate sidebar. The current Xcode target is iPhone-only and portrait-only in both Debug and Release (`ios/Covalent.xcodeproj/project.pbxproj`, `TARGETED_DEVICE_FAMILY = 1` and `UIInterfaceOrientationPortrait`), so its normal UI uses the phone drawer. Wide native-bridge cases simulate a larger embedded viewport; they are not evidence of observed iPad or landscape native support. **This is Chromium bridge simulation, not verification of the actual iOS app, WKWebView/WebKit rendering, or VoiceOver.** Those require a separate native-device/simulator accessibility pass; this Linux environment has no `xcodebuild`.

Coverage checks accessible expanded/control semantics; click, Enter, and Space; retained focus and button identity; hidden sidebar accessibility and Tab behavior; the exact 260px main-column expansion; preserved draft/conversation; empty history; chat navigation, files, personalization, and New chat after reopening; selected-file/draft/conversation preservation across phone/persistent transitions (including the mobile files overlay); and mobile overlay/scrim/navigation behavior. Scrim dismissal returns focus to the menu; selecting a chat preserves the existing composer autofocus. Collapse persists across all persistent-layout widths, including the former 1440/1441 boundary. Crossing into the drawer resets persistent collapse, so returning starts expanded. The same focused button survives the transition; if a sidebar link is focused on entry to the drawer, it stays visible in the open drawer and keeps focus on return. Browser isolation resets the component-memory collapse preference between tests.


## Native-host widget coverage

`native-widget.spec.ts` runs alongside generic widgets in `widget-desktop-light` and `widget-phone-dark`. It installs the `covalent` bridge before startup and checks GET/SSE rendering, all field types, structured submission plus the next ordinary message, reconnect, voice-mode disabling/restoration, and unknown-version text fallback. The desktop project uses mouse clicks; the phone project uses touch. This closes the generic-widget native-bridge coverage gap without claiming an installed-app test. See [the phone investigation](../../../docs/phone-widget-investigation.md) for findings and device diagnostics.

To opt into Linux WebKit phone coverage (including the generic-widget suite), install its browser and host dependencies, then run:

```sh
npx playwright install --with-deps webkit
PLAYWRIGHT_WEBKIT=1 npm run test:browser -- --project=widget-webkit-phone
```

The WebKit project's launch options do not inherit `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH`. It is optional so the default Chromium suite does not require a second engine. The investigation host downloaded WebKit but could not launch it because `libavif13` is missing; no WebKit success is claimed. Even a passing Linux WebKit run would not validate WKWebView integration, native cookies, locked-phone/background audio, or live mic/TTS. Use Xcode and an attached iPhone for those checks.
