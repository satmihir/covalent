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

The command builds the production app, then starts an isolated fixture server on
`127.0.0.1:5187`. It refuses to reuse an existing server. No running Covalent,
credentials, model calls, or real coding sessions are involved. The fixture
provides API snapshots and a real HTTP EventSource stream; the browser uses the
actual app, CSS animation, reply dialog, IntersectionObserver, and localStorage
read receipts. Fixture-only control endpoints are never part of Covalent.

Three tests run in each of desktop light, desktop dark, and a mobile Chromium
viewport (nine checks):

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
