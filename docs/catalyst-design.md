# Catalyst: design for a watch-and-fetch feed service

Written 2026-12-20 against Covalent `3080315` and re:agent `2865c981`
(`Cargo.toml:8`). **Status: proposal. Nothing is built.** Like the other pages
here, when the code and this page disagree, the code is right.

## Goal

Give Covalent, and later any agent, the plumbing for a "here is what is new for
you" feature in the style of ChatGPT Pulse: keep pulling from sources the user
cares about, remember what came back, and serve it on request.

Catalyst is the clock and the memory. The agent supplies the taste: which
things to watch and what is worth showing.

Not in this design:

- A model inside Catalyst. It fetches, dedupes, stores and serves. It does not
  rank, summarize or decide relevance.
- Sources that need a login: private repositories, mail, calendars. They wait
  for a secrets design.
- Open-ended "anything new about X" search. That needs a search API and is the
  last milestone.
- Scraping pages that offer no feed or API.
- Mining chats for interests without the user asking.

## Recommendation

Build Catalyst as a Rust library crate in this repository, model-free, with its
own SQLite file. Covalent embeds it, as it embeds re:agent, so "one program,
one data folder" stays true. A thin HTTP and MCP face over the same operations
comes later, as a standalone binary for other agents.

Ship four things first: a store, a guarded fetcher, a scheduler and two
adapters (`rss` and `json`). Everything else is a preset or a later milestone.

## Vocabulary

| Word | Meaning |
|---|---|
| Adapter | Code that knows one kind of source. Compiled in. Agents cannot add one. |
| Watch | One adapter, its parameters, a cadence and a namespace. Agents create these at run time. |
| Item | One thing a watch found: a post, a release, a changed value. |
| Namespace | Whose watches and items these are. One per host agent. Covalent's is `covalent`. |
| Cursor | An item sequence number. "Give me everything after this." |
| State | What the user did with an item: `new`, `seen`, `liked`, `dismissed`. |

Adapters grow slowly and watches grow fast. "Add a source" should almost always
mean a new watch, not new code.

## Shape

```
  agent (model)                 UI (page, phone)
       |                              |
   control plane                  data plane
   watch_add, watch_list ...      list items, mark state
       |                              |
       +----------- Catalyst ---------+
                        |
        scheduler -> adapters -> fetcher -> the internet
                        |
                   catalyst.db
```

Two planes, on purpose. The model registers watches. The page reads items
straight from the store, so a glance at the feed costs no tokens.

Where it lives:

- `Cargo.toml` becomes a workspace with one member, `catalyst/`. Covalent
  depends on it by path.
- Catalyst opens `catalyst.db` beside `covalent.db` in the data folder. A
  separate file means moving Catalyst to its own repository later is a file
  move and a `git filter-repo`, not a migration.
- The crate must not import anything from Covalent or re:agent. That rule is
  what keeps the later extraction cheap.

## Data model

```sql
CREATE TABLE watches (
    id TEXT PRIMARY KEY NOT NULL,
    namespace TEXT NOT NULL,
    adapter TEXT NOT NULL,
    params TEXT NOT NULL,            -- JSON, normalized by the adapter
    label TEXT NOT NULL,             -- "Rust blog"
    reason TEXT NOT NULL,            -- why it exists: "follows Rust releases"
    interval_s INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('active','paused','failing')),
    created_at_ms INTEGER NOT NULL,
    next_run_at_ms INTEGER NOT NULL,
    last_run_at_ms INTEGER,
    last_ok_at_ms INTEGER,
    last_error TEXT,
    failures INTEGER NOT NULL DEFAULT 0,
    carry TEXT,                      -- ETag, Last-Modified, adapter paging state
    UNIQUE (namespace, adapter, params)
);

CREATE TABLE items (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,   -- the cursor
    watch_id TEXT NOT NULL REFERENCES watches(id) ON DELETE CASCADE,
    namespace TEXT NOT NULL,
    external_id TEXT NOT NULL,       -- the source's ID, or a content hash
    title TEXT NOT NULL,
    url TEXT,
    summary TEXT NOT NULL,
    published_at_ms INTEGER,
    fetched_at_ms INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('new','seen','liked','dismissed')),
    state_at_ms INTEGER,
    UNIQUE (watch_id, external_id)
);
CREATE INDEX items_feed ON items(namespace, state, seq);
```

Notes:

- `reason` is free text from whoever created the watch. It lets the user see
  why a watch exists, and gives a later curation step something to rank by.
- `UNIQUE (namespace, adapter, params)` makes creating the same watch twice
  return the first one.
- Catalyst stores `state` but never interprets it. Likes and dismissals are
  data for the host to use.
- The first item to arrive wins. Edits to a post are ignored in v1.
- Items are deduped per watch. Collapsing the same link from two watches waits
  until it actually annoys.

## Fetching

The scheduler is one task that sleeps until the earliest `next_run_at_ms`.

| Rule | Value |
|---|---|
| Cadence | Per watch. Default 1 hour, floor 15 minutes, ceiling 7 days. |
| Jitter | Plus or minus 10% on every run, so watches do not fire in step. |
| Concurrency | 4 runs at once, 1 per host, at least 5 seconds apart per host. |
| Conditional requests | Send `If-None-Match` and `If-Modified-Since`. A 304 is a success with no items. |
| Failure | Double the wait each time, to at most 24 hours. Honor `Retry-After`. |
| Failing | After 10 failures in a row the watch is `failing`. It still retries daily. |
| First run | Only the 3 newest items are `new`. The rest are stored as `seen`. |
| Per run | At most 50 items, 2 MiB of body, 20 seconds. |
| Text | Plain text only. Title capped at 300 bytes, summary at 2,000. |
| Retention | 90 days and 500 items per watch. Liked items are kept. |
| Quota | 200 watches per namespace. |

The first-run rule matters more than it looks. Without it, adding a blog floods
the feed with its last fifty posts.

Health is part of every watch: last run, last success, last error, next run,
failure count and item count. A watch that has returned 404 for three weeks
must not look the same as a quiet one.

## Adapters

An adapter does three things. The signatures are a sketch, not final:

```rust
trait Adapter {
    /// Schema is the JSON Schema of the parameters, shown to agents.
    fn schema(&self) -> Value;
    /// Check refuses bad parameters and returns them normalized.
    fn check(&self, params: &Value) -> Result<Value, Refusal>;
    /// Fetch does one poll through the guarded fetcher.
    async fn fetch(&self, params: &Value, carry: &Carry, http: &Fetcher) -> Result<Batch, FetchError>;
}
```

Adapters never open a socket themselves. They go through `Fetcher`, which
holds every network rule in [Safety](#safety).

| Adapter | Parameters | Covers |
|---|---|---|
| `rss` | `url` | RSS, Atom and JSON Feed: blogs, YouTube channels, subreddits, arXiv, podcasts, GitHub release feeds. |
| `json` | `url`, plus paths for `items`, `id`, `title`, `url`, `summary`, `time` | Any public JSON API. |
| `hn` | `query`, `min_points` | Hacker News. A preset over `json`. |
| `github` | `repo`, `kind` (releases, issues, pulls) | Public repositories, without a token. A preset over `json` and `rss`. |

The `json` paths are a deliberately small language: dots, `[n]` and `[*]`. Not
JSONPath.

`json` also gives change detection for free. Point `items` at a single value,
such as a version number, and with no `id` path the item's ID is the hash of
the value. A new value is a new item.

New dependency: one feed parser (`feed-rs` is the candidate). `reqwest`,
`rusqlite`, `sha2` and `tokio` are already here.

## API

One set of operations, exposed three ways: Rust methods now, HTTP routes and
MCP tools with the standalone binary.

| Plane | Operation | Does |
|---|---|---|
| Control | `adapters` | List adapters and their parameter schemas. |
| Control | `watch_add` | Create a watch. Returns the existing one if it is a duplicate. |
| Control | `watch_list`, `watch_get` | Watches with their health. |
| Control | `watch_update` | Change label, reason, interval, or pause and resume. Not parameters. |
| Control | `watch_remove` | Delete a watch and its items. |
| Control | `watch_run` | Fetch now, at most once a minute per watch. |
| Data | `items` | Filter by `after` cursor, state, watch and text. Newest first, paged. |
| Data | `mark` | Set the state of one or more items. |
| Data | `subscribe` | A broadcast of "this namespace has new items". |

Every operation takes a namespace. In the standalone binary the namespace comes
from the caller's access token, never from an argument, so one agent cannot
read another's feed.

MCP has no dependable push, so an MCP agent polls `items` with its cursor.
`subscribe` is for hosts that embed the library, and becomes an SSE route in
the binary.

## Covalent on top

**Wiring.** `serve()` in `src/main.rs` opens Catalyst beside the store and
starts the scheduler on the same runtime.

**Model tools.** New host tools in `src/tools.rs`, declared like the coding
tools (`declarations`, `src/tools.rs:50`) with their own prompt section:

- `watch_add`, `watch_list`, `watch_update`, `watch_remove` for the control
  plane.
- `feed_read`, so "what's new?" works by voice.

The model creates a watch when the user asks for one, or after a yes to its own
suggestion. It names the adapter, the address and the cadence in its reply.

**Page routes.** In `src/http.rs`, for the page and not the model:

- `GET /api/feed` and `POST /api/feed/items/{seq}` for items and their state.
- `GET /api/watches`, `PATCH` and `DELETE /api/watches/{id}` for the settings
  list.
- A `Feed` variant on `chats::Event` (`src/chats.rs:149`), so the unread count
  updates over the existing SSE stream.

**Page.** A Feed entry in the sidebar with an unread count. Each card shows
title, source label, age and summary, with open, like and dismiss. "Ask about
this" starts a chat with the item quoted as context. A Watches list in settings
shows health and has pause and delete.

**Where interests come from.** What the user asks for in a chat, and what they
wrote in personalization (`Personalization::context`,
`src/personalization.rs:60`), which the model can already see.

**Digest, later.** Once a day, one tool-free model call ranks that day's new
items against personalization and past likes and dismissals, and writes a short
brief. It runs the way titles do (`title_options`, `src/chats.rs:86`). The
digest lives in Covalent's database, not Catalyst's. This is the step that
turns a feed reader into something Pulse-like, and it is Covalent's job.

## Safety

**Agent-chosen addresses are the main risk.** Covalent listens on loopback
because re:agent's Session API is trusted-local with no authorization of its
own (`src/main.rs:90`). A watch on a loopback or tailnet address would walk
straight past that. So `Fetcher`:

- allows `https` on port 443 only, and refuses addresses with a user or
  password in them;
- resolves the name itself and refuses loopback, private, link-local,
  carrier-grade NAT (`100.64.0.0/10`, which is Tailscale), unique-local IPv6
  and cloud metadata addresses;
- connects to the address it checked, so a second DNS answer cannot swap it;
- follows at most 3 redirects and checks each hop the same way.

**Items are untrusted text.** They come from the internet and may be written to
steer a model. Whenever items reach a model, through `feed_read` or the digest,
they are framed as data and not instructions, the way coding notices are
(`src/chats.rs:61`). HTML is reduced to plain text on the way in. The page
renders items as text and opens only `https` links.

**No secrets.** Parameters are stored in plain text and shown in the settings
list. v1 has no place to put a key, and the tool descriptions say so.

**Politeness.** A generic `User-Agent`, conditional requests, the per-host
spacing above, and `Retry-After` honored.

**Privacy.** The watch list is a list of the user's interests. It stays in the
data folder. Each source learns only that someone polls it.

## Testing

All offline. A scripted local server plays the sources, as the HTTP tests
already do for OpenAI (`src/http.rs:1624`). The clock is injected so scheduler
tests never sleep. `Fetcher` takes a test-only allowance for loopback, and the
address rules get their own table-driven test. No test reaches the network.

## Decisions

Settled in discussion on 2026-12-20:

- Catalyst is model-free. Curation belongs to the host.
- Control and data are separate planes.
- Agents create watches, never adapters.

Still open, with a recommendation each:

1. **Where it lives.** A crate in this repository until a second client
   exists, then its own repository.
2. **The name.** "Catalyst" collides with Mac Catalyst in every search next to
   an Xcode project. Fine as a working name; worth a second look before a
   public repository.
3. **Watches without asking.** Not in v1. The model may suggest, the user says
   yes.
4. **Digest model and hour.** The title model, once in the early morning, and
   off until asked for.
5. **GitHub token.** None in v1. 60 requests an hour without one is enough
   with conditional requests, since a 304 does not count.

## Milestones

- [x] C0. This page. **Active: waiting for review.**
- [ ] C1. The crate: store, guarded fetcher, scheduler, `rss` and `json`, the
  Rust API, offline tests.
- [ ] C2. Covalent wiring: host tools, page routes, the Feed page and the
  Watches list.
- [ ] C3. `hn` and `github` presets. Health in the page.
- [ ] C4. Daily digest in Covalent.
- [ ] C5. Standalone binary: HTTP, MCP, a token per namespace.
- [ ] C6. Search adapter, for "anything new about X".

C1 and C2 together are the first thing worth using. C5 is where "many agents"
becomes true, and nothing before it should make C5 harder.
