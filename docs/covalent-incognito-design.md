# Covalent: incognito conversations (text and voice)

Written 2026-12-25 against the `incognito-voice-design` worktree at `a307f58`,
with re:agent pinned to `b90d5ae`, reactor to `8ad74b1` and Distill to `88ac483`
(`Cargo.toml:8-10`). **Status: implemented, 2026-12-25** (see
[Implementation notes](#implementation-notes) below). The design text that
follows records the baseline; line numbers will drift, and the code is the
source of truth.

## Implementation notes

What was built, and where it departs from the design below:

- **re:agent.** Covalent builds on re:agent `e43a334` (satmihir/re-agent#357),
  whose `SessionOptions { in_memory: true, .. }` turns off checkpoints and every
  trace at the source. That closes the gating dependency in §6.1. reactor's
  `main` still pins re:agent `1a3665c`, so a temporary `[patch]` in
  `Cargo.toml` builds reactor `8ad74b1` on the same re:agent. It names the
  `www.github.com` host because Cargo needs a patch to name another source.
  Remove it once reactor pins `e43a334` or later.
- **One in-memory registry, not an in-memory SQLite store (§4.2).** The
  incognito code is its own module, `src/chats/incognito.rs`. Each chat is a
  `Room` holding its live in-memory `SessionApi` and the displayed messages.
  The durable `Chats` paths are untouched, and they never see an incognito ID:
  - `incognito_guard` in `src/http.rs` sends every `/api/chats/{id}/…` request
    for a live or recently ended incognito ID to the incognito handlers.
  - It allows only GET and DELETE on the chat, POST `messages` and `cancel`,
    and GET `…/speech`. Everything else gets `403 incognito_unsupported`, or
    `410 incognito_ended` once the chat has ended.
  - It answers the two MCP review GETs as empty, because the page and the
    iPhone app poll them.
  - It marks every response `Cache-Control: no-store`.

  The `Chats::reply` lookup used for reading aloud checks the registry first,
  so voice needed no client change.
- **Session.** `Launch::incognito_options` sets `in_memory`, `tool_free`, web
  search, no host tools, no MCP and no images. The instructions are
  `prompt.txt` without its personalization, memory and files sections, plus
  an incognito section. The Session's tool-free workspace path is never
  created. Web search reaching the provider with `tool_free` set (§6.3) is
  confirmed in re:agent's `run_loop.rs` and by test. Confirmations and widgets
  stay off (§6.2).
- **Lifecycle.**
  - Ended IDs are remembered in memory, up to 4096 of them, so they get `410`.
    After a restart they get `404` from the durable path, which checks the
    store before any Session.
  - The idle sweep ends a chat 30 minutes after its last request, unless a
    reply is pending. `COVALENT_INCOGNITO_IDLE_MS` exists for tests.
  - A full Session ends with `409 incognito_full`, never a reopen.
  - A spoken "end incognito" ends the chat on the server too, so the iPhone
    app's voice gets the same command. The web app ends the chat locally and
    doesn't send the words.
- **Web.**
  - The sidebar's hat-and-glasses button opens `/incognito`, which is a chat
    route.
  - In incognito, the view shows a slate stripe, an "Incognito" title, an End
    incognito button, a banner above the composer, and a voice-mode label and
    orb.
  - Voice mode plays a two-tone cue made in the browser. There is no spoken
    "Incognito.", which would have needed a recorded clip.
  - Leaving for another chat ends the incognito chat without asking, because a
    native `confirm()` doesn't show in the iPhone app's WKWebView. Unlike §9,
    the ID is not kept in `sessionStorage`, so a reload leaves the chat to idle
    out.
  - The model pick in incognito doesn't overwrite the remembered default.
- **Not done:**
  - an ephemeral `URLSession` and a lock-screen "Incognito" title in the
    iPhone app. The app relies on `no-store` and on the web page's indicator.
    This environment has no Xcode.
  - `RLIMIT_CORE`.
  - the `strace` audit (§10.1 N3).
- **Tests:**
  - `tests/bugs/incognito.rs` drives the real binary against a fake provider
    for chat, transcription and read-aloud, with isolated `HOME`,
    `XDG_CACHE_HOME` and data folders and unique markers. It covers N1, N2,
    N4 (by route), N5, N6, P1–P4, V1–V3 and V6.
  - `src/chats/incognito.rs` has unit tests for the Session options and the
    end phrase.
  - The web app has `src/incognito.test.ts` and
    `tests/browser/bug-incognito-chat.spec.ts`.
  - Two mutations were tried: incognito saving to disk, and incognito reading
    personalization. The tests failed on each.

Each claim is marked as one of:

- **[verified]**: read in this tree or in the pinned dependency source under
  `~/.cargo/git/checkouts/`.
- **[assumed]**: inferred from code that was not followed all the way, or from
  documentation. Each one has a check in the verification plan.
- **[upstream]**: depends on a re:agent, provider or browser behavior that
  Covalent doesn't control.

## 1. Goal and non-goals

An incognito conversation:

1. **Is not persisted.** Nothing that reveals its content, and nothing that
   says it existed, is written to Covalent's data folder, re:agent's cache, or
   any other disk Covalent controls. That covers messages, transcripts,
   activity, titles, traces, checkpoints, files and indexes.
2. **Reads no personalization or memory, and writes none.** That means no
   personalization fields, pinned facts, `search_memory`, `remember`, evidence
   candidates, notes or history indexing, in either direction.
3. **Works with both text and the existing voice interface**: web voice mode,
   web dictation, read-aloud, and the iPhone app's voice session. It uses the
   same routes and client loop as an ordinary chat.
4. **Keeps a multi-turn context in memory only**, for as long as the
   conversation is open in this server process.

Non-goals:

- **Hiding the conversation from the model or voice provider.** Content still
  goes to the chat model's provider and, for voice, to OpenAI (see §8).
- **Protecting against someone with live access to the machine.** That person
  can read process memory or swap.
- **Coding sessions, MCP, Google tools, files and images in incognito.** These
  are disabled in v1 (see §7).

## 2. How a conversation works today

### 2.1 Text, end to end [verified]

1. **Web client.** `App.send` (`web/src/App.tsx:681`) adds optimistic rows. It
   then calls `openedChat()` (`App.tsx:651-679`), which `POST`s `/api/chats`
   through `api.create` (`web/src/api.ts:360-361`) on the first send and pushes
   `/c/{id}` (`App.tsx:413-415, 674`). Finally `api.send` `POST`s
   `/api/chats/{id}/messages` with `{request_id, text, spoken, attachments,
   confirmation_id?}` (`api.ts:371-378`, `App.tsx:760`).
2. **Routes.** The routes are in `src/http.rs:158-164`. `create`
   (`http.rs:596-631`) calls `Chats::create_with_mcp`. `send`
   (`http.rs:910-926`) calls `Chats::send_bound(id, request_id, text, spoken,
   attachments, confirmation_id)`.
3. **Chat creation** (`src/chats.rs:779-853`) does the following:
   - Creates `data/workspaces/<folder>/` (`:812-816`).
   - Builds `Launch::chat_options` (`:186-222`) from the instructions in
     `src/prompt.txt` plus the image, coding, MCP, confirmation and widget
     prompts. The options set `web_search: true`, the `image_generation` key
     and `host_tools = tools::declarations(..)`, and leave `checkpoint` at its
     default of `true`.
   - Adds the memory tools: `options.host_tools.extend(self.memory.tools())`
     (`:818`).
   - Opens the re:agent Session (`session_api::open_session`, `:828`). Its
     Session ID becomes the chat ID (`:839`).
   - Routes host tools with `attach` (`:840`, `:2264-2312`).
   - Writes the `chats` row (`store.rs:283`).
4. **Sending** (`send_inner`, `chats.rs:1133`):
   - Computes `told(&store.personalization()?, self.memory.context())`
     (`chats.rs:1498`, `src/personalization.rs:39`).
   - If that differs from what the chat was last told, prepends it to the
     user's words (`:1530, 1544-1547`) and records a `personalization_offers`
     row.
   - Prepends open job questions (`:1537-1543`). A spoken turn adds the
     `SPOKEN` note (`:85-92`, `note()` at `:3079-3087`).
   - Records the user row and a pending assistant row (`insert_turn`,
     `store.rs:1001`), spawns `await_reply` (`:1732`, body at `:2662`) and
     spawns the title (`:1733-1765`, `write_title` at `:3064`).
5. **Streaming.** Previews live in an in-memory map and are broadcast on
   `Chats.events`, a `tokio::sync::broadcast` channel (`chats.rs:464, 504`).
   Clients receive them through SSE `GET /api/events` (`http.rs:1102-1113`).
   Activity is written to `messages.activity` while the reply is pending
   (`store.rs:1096`).
6. **After the reply** (`chats.rs:2845-2853`), three things happen:
   - `finish_message` (`store.rs:1114`) writes the final row.
   - `keep(Some(chat_id))` (`:517-525`) adds the turns to Distill's history
     index in `data/memory/history` and spawns embedding.
   - `gather` (`:2857-2868`) sends the user's last message to a throwaway
     evidence Session (`src/evidence.rs:15`) and writes candidates under
     `data/memory/`.

### 2.2 Voice, end to end [verified]

Voice adds nothing to the server's chat logic. It is a client loop around the
same routes:

1. **Capture.** Web voice mode (`web/src/Voice.tsx`) runs the Silero detector
   (`Voice.tsx:139-159`) and streams 16-bit PCM over the `/api/listen`
   WebSocket (`Voice.tsx:65`, `web/src/listen.ts:54, 96-103`).
2. **Transcription.** The server relays the audio to OpenAI
   `gpt-live-transcribe` (`src/speech.rs:24, 152-164`). The fallback sends a
   whole WAV to `POST /api/transcribe`, which calls `gpt-transcribe`
   (`speech.rs:22, 102-117`; `http.rs:952-964`). Dictation
   (`web/src/work/Dictate.tsx:39-68`) uses the same fallback route and only
   fills the composer.
3. **Sending.** `VoiceLoop.heard` (`web/src/voiceLoop.ts:72-92`) calls
   `App.send(text, spoken=true)` (`App.tsx:681-686, 815`). That is the same
   `POST /api/chats/{id}/messages` with `spoken: true` (`http.rs:458-460,
   916-923`).
4. **Read-aloud.** `GET /api/chats/{id}/messages/{reply}/speech`
   (`http.rs:974-1015`, `Cache-Control: no-store` at `:1013`) calls
   `Chats::reply` (`chats.rs:705-728`). **That function loads the reply from
   SQLite** (`store.message(message_id)`) and uses the preview map only while
   the row is `pending`. `speakable.rs` turns the text into plain sentences in
   memory, and `speech.rs` streams them to `gpt-realtime-2.1-mini` with
   `"conversation":"none"` (`speech.rs:25-26, 135-148, 255-265`).
5. **iPhone app.** The app calls the same routes from
   `ios/CovalentVoice/Sources/CovalentVoice/Server.swift`: `api/transcribe`
   (`:106-108`), `api/chats/{id}/messages` with `spoken: true` (`:112-119`),
   `.../speech` (`:139-167`), polling `GET api/chats/{id}` (`:170-176`),
   `api/listen` (`:179-183`) and `cancel` (`:186`). The web page hands the
   chat ID over the native bridge (`App.tsx:834-840`), and the app starts
   `VoiceSession` (`ios/Covalent/ChatView.swift:119-130`). Background audio is
   enabled (`ios/Info.plist:9-12`).
6. **Spoken widget answers.** `widget_voice::interpret`
   (`src/widget_voice.rs:174-215`) opens a separate tool-free Session with
   `checkpoint: false`. Clarifications write `widget_voice_clarifications`
   rows (`chats.rs:1061-1129`, `store.rs:619`).

**What this means for incognito [verified]:** voice inherits every
persistence and personalization path of text. It also adds two dependencies on
durable state: read-aloud looks up the reply by ID in SQLite, and iOS polls
`GET /api/chats/{id}`. Both have to be served from memory for an incognito
chat. If they are, voice works the same in incognito with **no change to the
client voice loop**.

### 2.3 The Reactor and re:agent boundaries [verified]

- **re:agent (in-process library).** Each chat is a `SessionApi`.
  - A checkpoint goes to `<cache>/reagent/sessions/<id>/checkpoint.json`
    unless `SessionOptions.checkpoint` is `false`
    (`re-agent/rust/src/session_api/types.rs:36, 74`; the save is skipped at
    `checkpoint.rs:669-683`).
  - **Every Run writes a trace** to `<cache>/reagent/runs/<run>/events.jsonl`
    (`trace.rs:177-205`). That includes compaction and control operations.
    The path comes from config `trace_file`/`trace_dir` or the cache root, and
    **`SessionOptions` exposes neither, nor any way to turn traces off**
    (`session_api.rs:331-376`).
  - Images go to a content-addressed cache, `<cache>/reagent/images/`
    (`images.rs:358-369`).
  - `<cache>` is `$XDG_CACHE_HOME`, else `~/.cache`, or `~/Library/Caches` on
    macOS (`cache.rs:4-18`). It is process-wide.
- **Reactor (separate processes).** Coding work goes through
  `reactor::Config::new(data/reactor, [exe, "reactor-seat"])`
  (`src/coding.rs:206-224`).
  - Reactor persists `data/reactor/reactor.db`, whose session spec includes
    the task brief, along with logs in `data/reactor/logs/<id>.log`, worktrees
    and Claude Code state (reactor `registry.rs:9-77`, `lib.rs:357, 440, 550`,
    `claude.rs:273-288`).
  - Seats outlive Covalent (`coding.rs:63-65`).
  - Covalent links each job to its chat in its own `jobs` tables
    (`src/jobs.rs:24-86`) and writes notices back into the chat when a coding
    turn ends (`chats.rs:2630-2660`).
  - **Anything that crosses into Reactor is durable by design.** So the
    incognito design does not cross that boundary (§7).

## 3. Persistence inventory

The **Today** column describes an ordinary chat. **Incognito** is the
required behavior. **Enforced by** names the mechanism in §4.

| # | Path | Today | Incognito | Enforced by |
|---|---|---|---|---|
| 1 | `chats` row, title, model, timestamps (`store.rs:283, 348, 1594`) | SQLite `data/covalent.db` | in-memory only | ephemeral store (§4.2) |
| 2 | `messages`: user, pending and final rows, activity, sources, images (`store.rs:1001, 1096, 1114`) | SQLite | in-memory only | ephemeral store |
| 3 | `personalization_offers`, `chats.personalization*` (`store.rs:419, 441, 1061`) | SQLite | never created | personalization gate (§4.3) |
| 4 | `conversation_confirmations`, `widget_voice_clarifications` (`store.rs:619, 712-848`) | SQLite | not reachable: widget tools are off (§7) | tool set |
| 5 | `coding_notices`, `coding_replies`, `jobs*`, `job_*` (`store.rs:143-155`, `jobs.rs:24-86`) | SQLite | not reachable: coding tools are off | tool set and guard |
| 6 | Distill history index and embeddings, `data/memory/history` (`chats.rs:511, 517-525, 2852`; `memory.rs:103-115`) | written after every reply, and **for every SQLite message at startup** | never written | not in SQLite, plus a `keep`/`gather` guard |
| 7 | Evidence candidates, `data/memory/` (`chats.rs:2853`, `evidence.rs:15-31`) | after every reply | never written | `gather` guard |
| 8 | Notes, `data/memory/notes` (`chats/notes.rs:35`) | background loop reads the history index | not reachable: not in history | (follows from 6) |
| 9 | Pinned facts, `remember` (`chats.rs:1867`, `memory.rs:274-298`) | written by tool | tool not declared | tool set and `attach` guard |
| 10 | `search_memory` reads (`chats.rs:1919-1974`) | reads all other chats | tool not declared | tool set and `attach` guard |
| 11 | Personalization and pinned-fact prepend (`chats.rs:1498-1547`) | read on every send | never read | personalization gate |
| 12 | re:agent checkpoint `<cache>/reagent/sessions/<id>/` | written | `checkpoint: false` | Session options |
| 13 | re:agent Run traces `<cache>/reagent/runs/*/events.jsonl` | every Run, including title, evidence and widget-voice sessions | **must not be written** | **[upstream]** re:agent option (§6), gating |
| 14 | re:agent image cache `<cache>/reagent/images/` | MCP and image previews | not reachable: no images, MCP or uploads | tool set |
| 15 | Workspace `data/workspaces/<folder>/`: uploads, file-tool output, generated PNGs (`chats.rs:812-816`, `files.rs:98-146`) | created per chat | never created | `tool_free` Session, uploads refused |
| 16 | Title Session (`chats.rs:1733-1765, 3064`; `title.rs:7-24`) | model call, its trace is kept, then `chats.title` | no title call | send path guard |
| 17 | Reactor `reactor.db`, logs, worktrees, Claude state | coding tools | not reachable | tool set and guard |
| 18 | `data/repos/` (`repo_clone`) | coding tools | not reachable | tool set |
| 19 | Push `data/push.db` and payloads (`push.rs:57, 129-206`) | coding-job events only | not reachable: no jobs | (follows from 17) |
| 20 | Logs (`eprintln!` only; no `tracing` or `log` crate) | IDs and errors. `title.rs:11`, `evidence.rs:29` and `notes.rs:48, 66` print provider or Distill error text, which may quote content [assumed] | no content in logs; incognito code logs no error text | review and test (§10) |
| 21 | Audio | never written by the server or web client [verified]; buffers stay in memory (`speech.rs`, `VoiceSession.swift:320-353`) | unchanged | (already true) |
| 22 | Browser storage | `localStorage` holds only the model pick, MCP notice and coding read markers (`App.tsx:56-66, 121`). Drafts are in memory (`App.tsx:134-159`). The service worker caches nothing (`web/public/sw.js:1`) | do not save the incognito pick to `localStorage`; keep the route out of history (§9) | client |
| 23 | HTTP caches | `no_store` covers only the MCP and Google sub-routers (`http.rs:123, 129`). Chat JSON routes (`http.rs:158-164`) have no `Cache-Control` | `Cache-Control: no-store` on every incognito response, and preferably on all `/api` | server middleware |
| 24 | iOS `URLSession.shared` (`Server.swift:205-209`) | default on-disk `URLCache` [assumed: may cache chat JSON] | ephemeral `URLSession` for an incognito voice session | client, plus 23 |
| 25 | Browser history and WebView back stack (`App.tsx:413-415`; `ChatView.swift:79-80`) | `/c/{id}` pushed | `history.replaceState` to `/incognito`; no ID in the URL | client |
| 26 | Swap and core dumps | OS level | process memory may be paged out. `panic = "abort"` (`Cargo.toml`) may produce a core dump if the OS allows it | documented limit; optional `RLIMIT_CORE=0` (§8) |

Two things are easy to miss here.

- **Startup indexing.** `keep(None)` at `chats.rs:511` re-indexes **every**
  message in SQLite, so any incognito row that ever reached SQLite would
  become searchable after a restart.
- **Leaks into other chats.** `search_memory` excludes only the calling chat
  (`except: Some(chat_id)`), so indexed incognito turns would show up in other
  chats.

Both are why the core rule is **never write incognito rows to the durable
store**, rather than "write and filter".

## 4. Server-side enforcement

### 4.1 One flag, fixed at creation

- **Request.** `POST /api/chats` accepts `{"incognito": true}`. `http::create`
  (`http.rs:596`) parses it, and the server calls a new
  `Chats::create_incognito(model, effort)`. The flag cannot be changed later,
  and no route converts a chat between modes in either direction.
- **Where the flag lives.** The server keeps it on an in-memory
  `Ephemeral` record, never in SQLite. The client never re-sends it on later
  requests. **The server decides by chat ID**: `Chats::is_incognito(id)` looks
  the ID up in the ephemeral registry. A client that forgets the mode, or an
  old client, cannot cause a write.
- **Fixed Session options.** The flag fixes what the Session is opened with:

  ```text
  SessionOptions {
      tool_free: true,            // no file tools, no host tools, no MCP (re:agent tools.rs:242-243, 762-763)
      checkpoint: false,          // no checkpoint (checkpoint.rs:669-683)
      web_search: true,           // hosted search; see §7 and the check in §10
      image_generation: false,
      agents: false, exec: false,
      host_tools: vec![],         // no remember/search_memory, coding, widgets
      mcp_servers: vec![], mcp_host_servers: vec![],
      origin: Some("covalent-incognito"),
      trace: false,               // [upstream] new option, see §6
      instructions: Some(INCOGNITO_PROMPT),
      ..
  }
  ```

  With `tool_free`, re:agent needs no real workspace (`session_api.rs:356-361`).
  Covalent passes a path that is never created, so `data/workspaces/` gets no
  folder.
- **Instructions.** `INCOGNITO_PROMPT` is `prompt.txt` minus the coding,
  image, MCP, widget and confirmation sections. It adds: "This conversation is
  incognito. You have no memory of the user and no tools except web search.
  Don't claim to remember or save anything."

### 4.2 Transient in-memory context

The incognito chat gets a parallel in-memory record with its own lock:

```text
struct Ephemeral {
    api: SessionApi,                 // re:agent history in memory: the model's multi-turn context
    chat: Chat,                      // display metadata: model, effort, created_at; no title
    messages: Vec<Message>,          // the displayed transcript, for GET /api/chats/{id} and /speech
    previews: same shape as Chats.previews,
    requests: HashMap<request_id, fingerprint>, // idempotent retries (§5)
    last_seen: Instant,              // idle expiry
    owner_epoch: u64,                // server boot ID, so stale clients get 404
}
Chats.ephemeral: Mutex<HashMap<ChatId, Ephemeral>>
```

- **Model context.** The model's context is the re:agent Session's own
  in-memory history. Covalent re-sends nothing. When re:agent compacts a long
  Session [assumed: compaction works in memory with `checkpoint: false`; see
  §10], there is no personalization to re-send, so `invalidate_personalization`
  and `reconcile_personalization` (`chats.rs:1380, 2151, 2937`) are skipped.
- **Display transcript.** The display transcript is `messages`. It feeds
  `GET /api/chats/{id}` (web reload, iOS polling) and `Chats::reply`
  (read-aloud). `Chats::reply` gets a branch: if the ID is ephemeral, read
  `messages` and `previews` instead of `store.message`. This one change is
  what makes voice work the same in incognito.
- **Events.** Events go out on the existing in-memory broadcast
  (`chats.rs:464`). `Event::Message` and `Event::Activity` carry
  `incognito: true` so clients render them in the right place. `Event::Title`
  is never emitted.

**Implementation choice.** There are two ways to build this:

- **(a)** Reuse `Store` against an in-memory SQLite connection
  (`Connection::open_in_memory`) for incognito chats. This gives
  `insert_turn`, `finish_message` and the message shapes for free.
- **(b)** Hand-written `Vec<Message>`.

**Recommend (a)** for code reuse, but only behind a `Chats::store_for(id)`
accessor:

- Every call site that today does `self.store.lock()` with a chat ID gets the
  right store.
- The durable `Store` gets an assertion. `insert_message` and `create_chat*`
  reject any ID present in the ephemeral registry, returning an error and
  logging the ID only. That is a second line of defense against a missed call
  site.
- `Store::turns(None)`, which feeds startup indexing, only ever sees the
  durable connection.

### 4.3 Guards at the choke points

Even with the separate store, these guards make the rules explicit and
testable:

| Choke point | Guard |
|---|---|
| `send_inner` personalization block (`chats.rs:1496-1547`) | if incognito: `personal = None`, `sent = None`, no `personalization_offers`, no `store.personalization()` or `memory.context()` call |
| open job questions (`chats.rs:1537-1543`) | skipped; incognito has no jobs |
| title spawn (`chats.rs:1733-1765`) | skipped |
| `keep` (`chats.rs:517`) and `gather` (`chats.rs:2857`) | return early for incognito IDs |
| `attach` (`chats.rs:2264-2312`) | refuse `remember`, `search_memory`, `session_*`, `job_answer` and `repo_*` for incognito IDs, even though they are never declared |
| `upload` (`chats.rs:1977`), `files`, widget responses, `switch_model`, `archive`, coding routes | `403 incognito_unsupported` for ephemeral IDs |
| `Chats::list` (`chats.rs:542`) | incognito chats are not listed. Only the device that holds the ID sees one (§9) |
| `delete` (`chats.rs:939`) | for an ephemeral ID: cancel the Run, drop the `SessionApi`, remove the record. No erase sweep is needed |

To make the guards unforgettable, implement them as a single
`fn mode(&self, id) -> Mode { Durable | Incognito }` consulted at the top of
each function. Do not scatter `contains_key` calls.

## 5. Lifecycle: disconnect, end, crash, retry

| Event | Behavior |
|---|---|
| **Client disconnects** (SSE drops, network blips, phone locks) | Nothing is lost. The record lives in server memory until it ends. The client reconnects SSE and re-reads `GET /api/chats/{id}`, as today. A reply in progress keeps running. iOS background voice keeps working, because it is the same server-side state. |
| **Idle expiry** | With no request for **30 minutes** (configurable with `COVALENT_INCOGNITO_IDLE`) and no reply running, the server drops the record. The next request gets `410 incognito_ended`. A timer thread sweeps once a minute. |
| **Explicit end** ("End incognito" or leaving the view) | `DELETE /api/chats/{id}`: cancel any Run (`chats.rs:2006`), drop the `SessionApi` and the in-memory store entries. Idempotent: ending an ID that is already gone returns `204`. |
| **Server restart or crash** | The conversation is gone. Nothing is recovered, because there is nothing on disk to recover. The `Store::open` recovery (`store.rs:213-250`) and `follow_jobs` never see it. After restart the client gets `404` (unknown ID; boot epoch mismatch) and shows "This incognito conversation ended when Covalent restarted". **This is the expected behavior, not a failure.** |
| **Reply interrupted mid-stream** (cancel, provider error) | The assistant message is marked `interrupted` in memory. The user can send again. If the Session is blocked, Covalent tries in-memory compaction once, as `chats.rs:1369-1390` does, without personalization. If that fails, the conversation reports "can't continue; start a new incognito chat". |
| **Paths that reopen the Session from its checkpoint** (`reopen` `chats.rs:2211`, `close_outdated` `:2248`, `session()` resume `:2217`) | Never taken for incognito. They need a checkpoint. `close_outdated` only applies to Google MCP servers, which incognito doesn't have. If a byte-budget or receipt `reopen` would be needed, the conversation ends with a clear message rather than silently losing context. |
| **Client retries a send** (same `request_id`) | The in-memory `requests` map deduplicates with the same fingerprint rule as today (`chats.rs:1176`): a repeat returns the original turn. Retry stays idempotent **only within this process**. After a restart the ID is unknown, so a retry gets `404`/`410`, never a duplicate in a new chat. The client must not auto-create a new incognito chat to retry into. |
| **Voice retries** | Read-aloud retries up to five times while pending (`voiceLoop.ts:33, 159-177`) and is served from memory. A transcription fallback retry carries audio only, which is never stored. |
| **Panic in a handler** | Release builds use `panic = "abort"`, so a panic counts as a crash (above). |

## 6. Upstream dependencies

1. **[upstream, gating] re:agent: turn traces off.** Today every Run writes
   `events.jsonl` with the full prompt (`trace.rs:177-205`). Covalent can't
   stop that through `SessionOptions` (`session_api.rs:331-376`).
   - **Ask:** `SessionOptions.trace: bool` (default `true`). When it is false,
     use `Trace::disabled()` (`trace.rs:34`) for Runs and owner operations,
     compaction included.
   - **Why not delete afterward:** Covalent already erases traces after Runs
     for evidence (`evidence.rs:48`) and on chat deletion (`erase.rs:13-40`).
     But deleting after the fact leaves content on disk until the delete runs,
     and leaves it for good on a crash. That breaks requirement 1.
     **Incognito must not ship before this option exists**, unless the owner
     accepts a "best effort until crash" interim, which this doc does not
     recommend.
2. **[upstream, nice to have] re:agent: allow host tools without workspace
   tools.** A `tool_free` Session drops host tools (`tools.rs:242-243`). That
   is why v1 has no confirmations or widgets. If re:agent allowed
   `tool_free` plus specific host tools, incognito could keep Yes/No buttons
   and spoken answers. Those would then need ephemeral confirmation state
   (§7).
3. **[upstream, to check] re:agent: hosted web search in a `tool_free`
   Session.** The provider's hosted search is configured apart from the tool
   specs (`session_api.rs:347-349`). That it still reaches the request when
   `tool_free` is set is **[assumed]**. If it does not, v1 incognito has no
   web search, and the spoken note's search guidance is dropped.
4. **[upstream] re:agent: in-memory compaction without a checkpoint is
   [assumed]** to work. See §10, test U3.

## 7. Tools and features in incognito

| Feature | v1 | Why |
|---|---|---|
| `remember`, `search_memory`, pinned facts, personalization | **Off** | Requirement 2 |
| Title generation | **Off** | A separate model call whose trace is kept. The header shows "Incognito" instead |
| Evidence and candidates, notes, history indexing | **Off** | Requirement 2 |
| Coding (`session_*`, `job_answer`, `repo_find`, `repo_clone`, `reagent_settings`) | **Off** | Crosses into Reactor, which persists by design, and seats outlive the conversation. Push would also carry job text |
| LAN MCP servers, Google tools | **Off** | MCP results can be cached as image previews (`<cache>/reagent/images`), and third-party servers may log. Consent state is persisted (`mcp-consent`) |
| File tools, uploads, image generation | **Off** | They write to `data/workspaces/` and the re:agent image cache. (Later: a per-chat directory on tmpfs that is removed on end. Not "no writes" on systems without tmpfs) |
| Confirmations and widgets, and spoken answers to them | **Off in v1** (`tool_free`) | They depend on host tools (§6.2). If enabled later, confirmation state goes to the in-memory store, and `widget_voice::interpret` must use the incognito Session options, with traces off |
| Web search | **On** if §6.3 holds | No local persistence; the activity row stays in memory. The query goes to the provider, the same as any model input |
| Voice mode, dictation, read-aloud, iPhone voice | **On** | Requirement 3; see §2.2 |
| Model and effort picker | **On at creation**; switching mid-chat **off** in v1 | `switch_model` goes through Session reopen paths that assume a checkpoint |
| Archive, delete | Archive **off**. Delete is "End incognito" | Archive hands the Session to `reagent --resume`, which needs a checkpoint |

## 8. Covalent's guarantees versus provider retention

**What Covalent guarantees (once §6.1 lands):**

- Nothing about an incognito conversation is written to Covalent's data folder
  or re:agent's cache: content, title, files, indexes, traces or checkpoints.
- Nothing is read from personalization or memory, and nothing is written to
  them.
- Logs carry IDs and error codes only.
- The conversation is gone after End, idle expiry, restart or crash.

**What Covalent does not control:**

- **Chat model provider.**
  - OpenAI chat requests go out with `"store": false` (re:agent
    `openai.rs:170`) **[verified]**, plus a `prompt_cache_key`
    (`openai.rs:172`) for provider-side prompt caching.
  - Anthropic requests are subject to Anthropic's retention policy.
  - Both providers may keep data for abuse monitoring under their own terms
    **[upstream]**, unless the account has a zero-data-retention agreement.
- **Voice provider (always OpenAI).** Covalent sends audio for transcription
  and reply text for speech (`speech.rs`). None of these requests carries a
  retention flag **[verified]**, and the realtime and transcription APIs have
  none to set. OpenAI's API data policy applies **[upstream]**.
- **The device and browser.**
  - The OS may page process memory to swap.
  - A crash under `panic = "abort"` can leave a core dump if core dumps are
    enabled. **Recommendation:** document this, and have Covalent set
    `RLIMIT_CORE` to 0 at startup (a small, separate change).
  - On the client, the iPhone app's default `URLCache` (inventory row 24) and
    browser HTTP caches are addressed by `no-store` plus an ephemeral
    `URLSession`. Screenshots, the OS app switcher snapshot and keyboard
    learning are outside Covalent's control.

The entry sheet says this plainly: "Not saved on this computer. Your words
still go to {model provider} and, in voice, to OpenAI."

## 9. User experience

**Entering**

- **Web:** a "New incognito chat" item next to "New chat" in the sidebar, and
  the shortcut `Shift+Cmd/Ctrl+N`.
- **Voice:** the phrase "start an incognito chat" is **not** supported in v1.
  A model-driven switch would mean a durable chat deciding to open a
  non-durable one. Entering is always an explicit UI action.
- **iPhone app:** the same sidebar item. The native voice bar can start
  directly in an incognito chat once the web page has created it and handed
  over its ID (`App.tsx:834-840`).
- **First time only:** a one-screen explainer (§8 text) with "Got it". Whether
  it has been seen is stored in `localStorage` as a boolean that reveals no
  content.

**While incognito (keeping the mode apparent)**

- **Visual.**
  - A distinct theme: a dark slate header with a mask icon and the word
    **Incognito** where the title would be.
  - A banner above the composer: "Incognito: not saved, no memory".
  - The composer placeholder: "Message incognito…".
- **Hidden controls.** Paperclip, files panel, model switch after the first
  message, archive and MCP toggles are hidden. They are not disabled-looking,
  so nothing invites a forbidden action.
- **Voice.**
  - The voice circle uses the incognito color and carries the mask icon.
  - **An audible cue** plays when voice mode starts in an incognito chat. It
    is a short distinct earcon, followed by a spoken "Incognito." the first
    time per conversation, synthesized locally from a bundled clip so no extra
    provider call is made.
  - The iPhone lock-screen and Now Playing title reads "Covalent: Incognito",
    so a locked-phone session still shows the mode.
- **Navigation.**
  - The URL becomes `/incognito` via `history.replaceState`, with no ID.
  - The ID lives in a React ref and `sessionStorage`. That gives
    reload-in-same-tab continuity. Clearing it on End is optional; it is
    meaningless after a restart.
  - The chat is never in the sidebar list. Other devices don't see it.
- **Model pick.** Picking a model in incognito does not overwrite the saved
  default in `localStorage` (`App.tsx:56-66`).

**Exiting**

- An **End** button in the header, and "end incognito" said in voice mode.
  The latter is handled client-side by the voice loop as a local command, not
  sent to the model.
- Both call `DELETE /api/chats/{id}` and show "Incognito chat ended. Nothing
  was saved."
- **Leaving the view** (selecting another chat or New chat) asks once:
  "Leave and end this incognito chat?" That keeps it simple and honest: an
  incognito chat in the background that the user forgot would contradict the
  mode. Idle expiry (§5) is the backstop.
- **Server ended it** (restart or idle): a full-width notice in place of the
  composer, "This incognito chat has ended", with "Start another".
- **Voice mode ending** leaves the chat incognito. Voice and incognito are
  independent.

## 10. Verification plan

The aim is evidence, not assurance. All Rust tests use the scripted provider,
as the existing tests in `tests/bugs/` and `src/*_tests.rs` do, with a
temporary `COVALENT_DATA_DIR` and `XDG_CACHE_HOME`.

### 10.1 No writes (filesystem proof)

- **N1. Whole-tree snapshot diff.** Start Covalent on temporary data and
  cache directories, and take a snapshot of every file's path, size, mtime and
  SHA-256 under both. Then:
  1. Create an incognito chat.
  2. Send three typed turns and three spoken turns (`spoken: true`).
  3. Fetch `/speech` for each reply.
  4. Send one turn that uses web search (scripted).
  5. Cancel one reply mid-stream, then End.

  Snapshot again. **Expected:** identical, except an allowlist decided ahead:
  `server.lock` and, only if already present, `covalent.db` with unchanged
  row counts and no change to SQLite pages beyond the header. Simplest is to
  assert the DB file's hash is unchanged.
- **N2. Canary search.** Every message in N1 contains a unique canary string,
  for example `INCOG-7f3a…`. After the run, and again after a **restart**,
  `grep -r` the data and cache directories for the canary, including binary
  files (the SQLite pages, Distill's index and embeddings). **Expected:** zero
  matches.
- **N3. Syscall audit (Linux, manual, once per release).** Run the binary
  under `strace -f -e trace=openat,creat,rename,unlink,write -o trace.log`
  during N1's flow. **Expected:** no `openat` with `O_WRONLY|O_RDWR|O_CREAT`
  under the data or cache directories after startup, apart from the
  allowlist.
- **N4. Durable-store tripwire.** A unit test calls the durable
  `Store::insert_message` with an ephemeral chat ID. **Expected:** error. A
  debug-build `debug_assert!` in the same place catches missed call sites in
  every other test.
- **N5. Log check.** Capture stderr during N1 and grep it for the canary.
  **Expected:** zero matches.
- **N6. HTTP headers.** Every response to an incognito ID carries
  `Cache-Control: no-store`, including `GET /api/chats/{id}` and `/speech`.

### 10.2 No personalization or memory, read or write

- **P1. No reads.**
  - **Setup:** set personalization to a canary (`PERSONAL-…`) and pin a fact
    (`PINNED-…`) through the existing APIs. Run a normal chat in which the
    user said `HISTORY-…`.
  - **Run:** an incognito turn.
  - **Check:** inspect the scripted provider's captured request. It contains
    none of the three canaries, and its declared tools include neither
    `remember` nor `search_memory`, nor any host tool at all.
- **P2. No writes.**
  - Snapshot `GET /api/memory`, `GET /api/notes`, `covalent candidates`
    output and Distill's history count.
  - Run N1's flow, including a scripted model reply that *attempts* a
    `remember` call. The tool is undeclared; the test calls `attach`'s handler
    directly to prove the guard refuses.
  - Snapshot again. **Expected:** identical.
- **P3. No leaks into other chats.**
  - After incognito turns containing `INCOG-…`, a normal chat calls
    `search_memory` for the canary.
  - **Expected:** no results, also after a restart. That covers the
    `keep(None)` startup path (`chats.rs:511`).
- **P4. No title or evidence call.** Count the scripted provider's Sessions.
  **Expected:** exactly one per incognito chat, with no title or evidence
  Sessions.
- **P5. Notes.** With `COVALENT_NOTES_MODEL` set to a scripted model, advance
  past the 30-minute quiet threshold (test clock). **Expected:** no notes
  request includes the canary.

### 10.3 Voice parity

- **V1. Spoken equals typed (server).** For the same scripted model, a
  `spoken: true` turn produces the same transcript shape in
  `GET /api/chats/{id}` as a typed turn. The only difference is the `SPOKEN`
  note in the provider request. Both pass N1, N2 and P1.
- **V2. Read-aloud from memory.** `GET /api/chats/{id}/messages/{reply}/speech`
  returns audio for:
  - a pending incognito reply, read from previews;
  - a complete one, read from the ephemeral store;
  - an ID that has ended, which returns `410` or `404`.

  Use the existing speech test double (`tests/bugs/speech_provider_error.rs`
  shows the pattern).
- **V3. `/api/listen` and `/api/transcribe`.** Stream PCM against the
  transcription test double and send the commit. **Expected:** the
  transcript reaches the client. N1's snapshot shows no audio and no
  transcript files.
- **V4. Web voice loop (Playwright).** Extend the voice-loop browser tests
  (`web/src/voiceLoop*.test.ts`, `web/tests/browser/`) with an incognito
  variant. Check that:
  - voice mode starts;
  - the incognito cue plays (an event is emitted);
  - a heard utterance sends with `spoken: true` to the ephemeral ID;
  - the reply plays;
  - "end incognito" ends the chat locally without sending it to the server;
  - the URL never contains the ID;
  - `localStorage` is unchanged apart from the explainer flag.
- **V5. iPhone app (manual, on a device).**
  1. Start incognito, enter voice and lock the phone.
  2. Talk for two turns.
  3. Unlock and check the transcript.
  4. Restart Covalent and check the "ended" notice appears.
  5. Run N2's canary grep on the server, and inspect the app container's
     `Library/Caches` (Xcode → Devices → Download Container) for the canary.
     **Expected:** none, which confirms the ephemeral `URLSession`.
- **V6. Lifecycle.**
  - Disconnect SSE mid-reply and reconnect: the reply is complete.
  - Idle expiry (test clock) returns `410`.
  - After a restart, the old ID gets `404` and a retried `request_id` creates
    nothing.
  - DELETE is idempotent.

### 10.4 Upstream checks

- **U1.** With the new re:agent `trace: false`, `<cache>/reagent/runs/` stays
  empty across N1.
- **U2.** Web search in a `tool_free` Session reaches the provider request
  (scripted capture).
- **U3.** Forced compaction of a `checkpoint: false` Session keeps working in
  memory, and no checkpoint directory appears.

## 11. Implementation outline (for later)

1. **re:agent:** add `SessionOptions.trace`, then bump the pin (the
   `bump-reagent` skill). This gates everything else.
2. **`Chats`:** add the ephemeral registry, `create_incognito`, `mode()`,
   `store_for()`, the guards in §4.3, the `Chats::reply` branch, the idle
   sweeper and the durable-store tripwire.
3. **HTTP:** the `incognito` field on create; `no-store` on every `/api`
   response; `410`/`404` semantics; refusal of unsupported routes.
4. **Web:** the entry point, theme, banner, `/incognito` route, voice cue and
   local "end incognito" command, the leave prompt, and a model pick that is
   not saved.
5. **iPhone:** an ephemeral `URLSession` for incognito sessions, and the Now
   Playing title.
6. **Tests:** §10, with N1, N2, P1–P3 and V1–V3 in CI.
7. **README:** a short "Incognito" section with the §8 text.

## 12. Open questions for the owner

1. **Interim traces.** Ship only after re:agent can turn traces off (the
   recommendation), or accept "deleted after each reply, may remain after a
   crash" for an early version?
2. **Idle expiry.** Is 30 minutes right? Longer is friendlier for voice
   pauses; shorter limits how long content stays in memory.
3. **Confirmations and widgets.** Are they worth the re:agent change (§6.2)
   for a later version?
