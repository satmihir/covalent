# Phone widget investigation

## Outcome

The reported installed-phone failure is **not reproduced or assigned a definitive
root cause**. No production behavior is changed by this investigation. A concrete,
reproducible explanation for **visible but disabled controls** is the existing
voice-mode gate: all widget controls are intentionally disabled while voice mode
is active (`web/src/App.tsx:575–580`). Ending native voice restores them. That
explains that symptom only; it does not establish why a widget would be missing
or a spoken answer would fail on the user's phone.

The repository does not contain a separate native widget decoder that needs to
learn a new tool-result type. Tests added here establish current-source parity
under a simulated native bridge, not correctness of an installed iOS binary,
WebKit, live speech, or a particular deployed server.

## Display and transport

- The phone app is a SwiftUI shell around **WKWebView**. It loads `server.base`,
  not bundled HTML/JavaScript (`ios/Covalent/ChatView.swift:62–84`). The Xcode
  target builds native sources/frameworks/resources, with no frontend build
  phase or web resource bundle (`ios/Covalent.xcodeproj/project.pbxproj:57–79,
  113–120`).
- The page's host detection checks `window.webkit.messageHandlers.covalent`
  (`web/src/nativeApp.ts:1–9`). The bridge starts/stops native voice; it does not
  carry displayed chat messages or decode widget specs
  (`ios/Covalent/ChatView.swift:103–121`).
- Both hosts use the same GET conversation and `/api/events` EventSource. Full
  `message` and `admitted` events retain the serialized message metadata; no new
  native widget event is required (`web/src/App.tsx:303–325`). Reconnect and
  foreground transitions take fresh snapshots (`web/src/App.tsx:266–272,
  303–310`). A disconnected/unsynchronized page disables answers, rather than
  dropping a widget type (`web/src/App.tsx:579–580`).
- Both hosts use `Thread` → `ConfirmationPanel` → `WidgetForm`, without a native-host
  condition (`web/src/Thread.tsx:469–478`; `web/src/ConfirmationPanel.tsx:28–29`). A
  generic widget is ordinary completed assistant-message metadata, not a raw
  host-tool result delivered to a second native renderer.

## Schemas, interaction, and capability gates

- Only completed assistant messages with valid version-1 widget metadata render
  forms. Unknown types/versions, extra keys, malformed specs, or invalid response
  values fall back to text **on both hosts** (`web/src/confirmation.ts:30–54`;
  `web/src/widget.ts:36–71`). These checks are intentional, not relaxed here.
- Archived chats, voice mode, dictation, incomplete synchronization, pending
  assistant replies, and sends disable answers (`web/src/App.tsx:575–580`). A
  conflicting revision or nonlatest question also disables its controls
  (`web/src/Thread.tsx:471–472`). Native voice replaces the composer with a
  native bar, not the thread. Stop voice in that bar to use the form.
- Existing sessions resume saved host-tool declarations; they do not silently
  acquire a newly added tool (`src/chats.rs:1322–1330`). Comparing a new browser
  chat with an old phone chat is therefore not a same-capability comparison.
  The embedded re:agent versus detached coding/Claude Code boundaries remain
  as documented in [reagent-widget-tool.md](reagent-widget-tool.md). There is no
  phone-specific `show_widget` capability negotiation.

## Bundles and caching

- The server serves a **filesystem frontend directory**. It defaults to
  `web/dist`, overridable with `COVALENT_WEB_DIR` (`src/main.rs:88,110`;
  `src/http.rs:64,103`). Building Rust alone does not build this frontend.
- WKWebView's initial page request bypasses local cache; JavaScript/styles have
  content-hashed names. However, an already-open view is not automatically
  replaced after deployment (`ios/Covalent/ChatView.swift:74–88`). Its process
  termination callback reloads the view (`ios/Covalent/ChatView.swift:174–176`).
- An old open page, different server addresses, an old deployed binary, or a
  stale/different `COVALENT_WEB_DIR` could explain differences. **None was
  observed on the user's device or running server.** The local production
  build and Vite test server do not establish what that phone received.

## Native voice is a separate request path

`VoiceSession` delegates sending to Swift `Server.send`, bypassing the page's
`App.send` (`ios/Covalent/VoiceSession.swift:69–83`). It posts exactly
`request_id`, `text`, and `spoken: true`, without `confirmation_id`
(`ios/CovalentVoice/Sources/CovalentVoice/Server.swift:62–69`).

That omission is **not a steady-state widget-answer failure** with current server
code: absent targets use the active question and allow both deterministic
normalization and natural interpretation (`src/chats.rs:810–852,879–880`). New
HTTP regressions exercise that exact native request body, including invalid
interpretation → clarification → ordinal answer, with unchanged structured
values and the adjacent assistant reply expected by native `pairedReply`.

There is a separate, unaddressed safety-parity gap: native voice does not capture
the question at utterance start, unlike the browser's captured-target checks
(`web/src/App.tsx:401–445`). A question change in flight can bind a native
transcript to the active question at admission instead. This is not evidence for
missing widgets, and a native lifecycle/target-binding change should be tested
with the Swift package and device/background behavior rather than presented as
an unverified rendering fix.

## Added tests and verification

- `web/tests/browser/native-widget.spec.ts`: simulated native bridge installed
  before App startup; all generic field types from GET; identical structured
  click submission and the next ordinary message; full-message SSE after a
  pending reply; missed-widget reconnect; voice-mode gating and restoration
  without losing selections; unknown-version readable-text fallback.
- These five scenarios run in both default widget projects: desktop mouse and
  phone touch, **Chromium**, ten additional checks.
- Two Rust HTTP regressions reproduce Swift's current target-less spoken body,
  deterministic/model answers, clarification, structured receipts, adjacent
  reply lookup, and the next ordinary spoken turn. Interpretation is scripted,
  not a paid/live provider test.
- Passed: `cargo fmt --check`, `cargo check`, **200 Rust tests** (serial), web
  typecheck, **70 frontend unit tests**, strict TypeScript check of the new
  browser test, production build, **189 Chromium browser checks** with one
  existing skip.
- The first expanded Chromium run exposed a test-fixture mistake: unconditional
  `tap()` on the desktop project. Activation now uses mouse or touch according
  to the project; the full rerun passed. No application defect was inferred
  from that test failure.
- An opt-in `PLAYWRIGHT_WEBKIT=1` phone project is available. WebKit downloaded,
  but its launch failed **before any app assertion** because this host lacks
  `libavif13`. No WebKit pass is claimed. See the browser test README for setup.
- `swift` and `xcodebuild` are absent. No native compilation/package tests,
  iPhone/simulator, real microphone/TTS, background/locked-phone, VoiceOver,
  native-cookie-store, or installed-app/deployment verification was possible.

## Exact next observation needed

On the phone, end native voice, fully close/reopen Covalent, and open the **same
chat on the same server address** as the browser. Record whether the widget is
missing, present but disabled (include its status text), or submits and errors;
include a screenshot and the chat ID. Do not send access tokens.

If it is still missing, use Safari Web Inspector on a Mac connected to that
phone to compare the loaded HTML's hashed JS URL and the authenticated
`GET /api/chats/<chat-id>` / `message` SSE payload against the working browser.
Check whether `messages[].widget` exists, its type/version/spec and lifecycle,
console errors, and whether `/api/events` remains connected. On the server,
verify the running binary revision and actual `COVALENT_WEB_DIR` contents and
rebuild/deploy the matching frontend if they differ. These are observations
needed to distinguish a deployment mismatch, schema fallback, transport
failure, and actual WKWebView-specific behavior—not claimed root causes.

## Subsequent integration from main

The follow-up branch also incorporates main's `ConfirmationPanel.tsx` rename
(to avoid colliding with `confirmation.ts` on case-insensitive macOS filesystems)
and its connection-epoch-guarded new-chat readiness fix. The combined browser
regressions answer newly arriving Yes/No and generic widgets without reloading,
then verify hidden answer rows and persisted frozen selections after reload.
These are source/build and new-chat behavior fixes, not a claim that the
installed-phone symptom or live device behavior was reproduced.

Post-merge verification: formatting/checking, **202 Rust tests**, **75 frontend
unit tests**, strict TypeScript checks, production build, and **207 Chromium
browser checks** passed, with one existing skip. The first full browser run had
one blank-page failure: its trace recorded `ERR_NETWORK_CHANGED` while loading
two JavaScript dependencies, before the app ran. The unchanged full browser
suite passed on rerun. Live device/mic/TTS limitations above remain unchanged.
