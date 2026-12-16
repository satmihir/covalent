# Browser checks

From `web/`:

```sh
npm ci
npx playwright install chromium
npm run test:browser
```

To use an installed Chrome instead of Playwright's download:

```sh
PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm run test:browser
```

The command runs all browser suites after building the production app. It
starts the sidebar suite's isolated Vite server on `127.0.0.1:5178` (all API calls
intercepted by its fixtures) and the status suite's production-build fixture server
on `127.0.0.1:5187`. Neither server may reuse an existing listener. See
[`browser/README.md`](browser/README.md) for Laptop/Desktop/Phone sidebar coverage.
Tests use explicit project file matches so neither suite is omitted or run under
the other suite's fixtures. A single worker protects the shared status snapshot.
No running Covalent,
credentials, model calls, or real coding sessions are involved. The fixture
provides API snapshots and a real HTTP EventSource stream; the browser uses the
actual app, CSS animation, reply dialog, IntersectionObserver, and localStorage
read receipts. Fixture-only control endpoints are never part of Covalent.

Three tests run in each of desktop light, desktop dark, and a mobile Chromium
viewport (nine checks). Two additional Laptop integration checks run in light and
dark mode (the Laptop-only case is intentionally skipped in the mobile project):

- All four dot states together; real animation changes; original solid accent
  and new static `--faint` circle; no dot for a thread with no session.
- Active to unseen on a completion snapshot invalidated over SSE, then unseen to
  faint after viewing the full reply; reload preserves the receipt; another run
  returns to active; a stop without a reply becomes faint, including a first run.
- Active overrides unseen; every linked reply needs its own receipt; a failed
  reply fetch stays unseen; reduced motion preserves the existing static active
  outline.

Screenshots of all four states, completion/unseen, and seen/faint are saved under
`test-results/` for visual inspection. Failure traces are retained there too.
`npm test` covers status precedence and snapshot/read-storage behavior separately.
Rust tests cover session watchers, concurrent runs, idle history across restart,
backfilling old stores, archiving, and the HTTP API. Browser fixtures do **not**
validate live model completion or the Rust-to-browser connection end to end, and
these Chromium checks do not cover Safari/WebKit or physical phones.

The history migration can recover existing coding notices, including failures
with no full reply. A stopped session from before this change that left no
stored notice cannot be reconstructed. New sessions retain their history even
when stopped without a notice or interrupted by a server restart.

The Laptop integration case receives a session completion while the sidebar is
collapsed, reopens to the unseen dot, views the full reply while collapsed, and
reopens to the faint dot. It checks the 260px main-column expansion, preserved
draft, and subsequent return to an animated active dot. Screenshots are saved as
`reopened-unseen.png` and `reopened-faint.png`.

## Conversation confirmation widgets

`confirmation-desktop-light` and `confirmation-phone-dark` run 31 cases each against
Vite on port 5178, using fully intercepted API requests and a controllable
EventSource mock that invokes `onopen` and supports disconnect/reconnect. Run just
these projects with:

```sh
npm run build
npx playwright test --project=confirmation-desktop-light --project=confirmation-phone-dark
```

Coverage includes Yes/No clicks and actual phone-emulation taps, exact typed
answers, explicit null binding, stale draft review (including U+0085), U+FEFF
preservation as ordinary text, ambiguous and attached text,
rapid duplicate dispatch, preserved drafts/files and their subsequent ordinary
send, malformed/unknown widget fallback, inert prompt text, stale GET/SSE ordering,
terminal-state reloads, conflicting revisions, disconnect/resync, a question that
arrives as a reply in a new chat and in an open one, archived/busy and
native-voice blocking, native keyboard behavior and 44px targets, unsupported
endpoints, uncertain button and typed answers retried only explicitly with the same
request, and prevention of fresh-message Retry for failed confirmation continuations.
Pending/answered screenshots are saved in each click case's output directory.

These tests validate the browser's protocol and interaction behavior, not server
admission, durable receipts, live speech recognition, or physical iOS/WebKit. The
native-voice case simulates the host bridge without opening a microphone.

Verification on 2026-12-01: `npm test` passed all 52 Node checks; `npm run build`
passed; the complete browser suite passed 123 checks with one preexisting mobile
skip (124 discovered). An initial full-suite launch collided with another test
run's port 5178; running serially with an isolated output directory succeeded.
A preceding focused run also hit a Playwright trace-file teardown collision;
the isolated-output rerun passed. No live provider or physical-device checks ran.
