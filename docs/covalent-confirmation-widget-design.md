# Covalent — structured conversation output: Yes/No confirmation

Written 2026-12-01 against the `confirmation-widget` worktree, with re:agent
pinned to `f74aa774` (`Cargo.toml:8`). **Status: implemented, 2026-12-01.** As with
[the image generation plan](covalent-image-generation-plan.md), the code is the
source of truth for current behavior. The source-line inventory below records
the design baseline, before implementation moved those lines.

Mihir approved both rollout decisions: emission in new chats only, and taps
disabled during active voice mode. Implementation lives in `src/confirmation.rs`,
the conversation/store/HTTP pipeline, and the web confirmation component and
state helpers. It adds no dependency update and no privileged approval path.

Implementation refinements from the dependency spike:

- re:agent caps each observed `ContentBytes` field at 4,096 bytes. The host tool
  therefore returns only `type`, `version`, and `fallback_text`; the matched
  validated arguments already contain the prompt. This avoids duplicating it.
  Prompt length remains at most 2,048 UTF-8 bytes; encoded arguments and outcome
  must also fit 4,096 bytes, so heavily escaped inputs may require shortening.
- The final collector rereads authoritative entries starting at the pre-Run
  cursor after the activity follower joins. Cursor expiration fails closed to
  plain text, rather than risking an incomplete count after compaction.
- Web normalization uses Unicode White_Space, matching Rust rather than
  JavaScript `trim()`, so unusual whitespace cannot bypass captured draft binding.

Automated coverage includes scripted HTTP/SSE flows, a real pending workspace
approval that survives a conversation Yes, store recovery, admission/persistence
failure injection, and browser interaction. No paid provider calls, Safari,
physical iPhone, VoiceOver, or locked-phone voice verification was performed.

Final checks: `cargo fmt --check` and `cargo check` passed;
`cargo test -- --test-threads=1` passed all 119 Rust tests;
`npm test` passed 52 Node tests;
`npm run test:browser` built successfully and passed 123 Chromium checks with
one preexisting mobile-only skip. Desktop and phone-emulation screenshots were
also inspected. An earlier parallel Rust run failed the existing
`native_cli::tests::auth_and_capability_fail_before_launch_and_hide_private_output`
assertion; it passed in isolation and in the full serial run. No native CLI
implementation changes were made to address that intermittent failure.

## Recommendation

Add one Covalent host tool, `show_confirmation`, that describes an ordinary
conversation question. Finish the assistant turn normally. Covalent validates
the tool outcome and final reply, persists an optional typed widget alongside
that assistant message, and shows inline **Yes** / **No** buttons. A click or
an unambiguous typed/spoken answer becomes the next ordinary user turn through
the same admission path. The server owns resolution, not the browser.

Ship one optional `Message.widget`, one confirmation-specific table, one
response endpoint, and one React component. Reuse existing message SSE events,
snapshots, Session host tools, and user/reply pairing. Do not build a component
registry, JSON UI language, arbitrary actions, forms, or a suspended-tool workflow.

**A conversation answer is not a tool approval.** Nothing in this design calls
the workspace-approval API or grants authority. “Yes” can express agreement to
a conversational read-back, just as it can today, but it cannot resolve a
privileged permission request.

## 1. Existing pipeline and constraints

These are observations, not proposed behavior. Line references describe the
source inspected for this document.

| Stage | Existing evidence | Design consequence |
|---|---|---|
| Model instructions and tools | `Launch::chat_options`, `src/chats.rs:97–132`, builds instructions and `host_tools`; `tools::declarations`, `src/tools.rs:35–85`, declares typed host tools. `Chats::attach`, `src/chats.rs:824–835`, installs their handler. | Use a Covalent host tool rather than provider-specific structured output. Titles remain tool-free (`src/chats.rs:81–94`). |
| Read-back today | `CODING`, `src/tools.rs:17–22`, tells the model to repeat the proposed coding task and wait for agreement. `README.md:94–100` explicitly says this is an instruction, not a security barrier. | The widget improves this interaction without claiming to enforce task authorization. It can also ask non-coding questions. |
| Ordinary send | `SendBody`, `src/http.rs:200–210`, carries `request_id`, text, spoken flag, attachments. `Chats::send`, `src/chats.rs:550–699`, serializes admission with chat/request gates, checks durable request IDs, calls Session admission, then saves a user/reply pair and broadcasts `Admitted`. | Reuse this path internally; do not create an independent model continuation mechanism. Account for its cross-store crash window. |
| Display versus model history | `store::Message`, `src/store.rs:38–61`, is explicitly independent of model context. `Store::insert_turn`, `src/store.rs:600–620`, transactionally saves the pair. | Persist display metadata separately; explicitly carry the answer's question context to the model. |
| Completion and preview | `Chats::await_reply`, `src/chats.rs:921–1010`, waits for a Run, distinguishes refusal from normal completion, joins the activity follower, and calls `finish_message`. `preview`, `1013–1036`, can replace speculative text. | Publish actionable widgets only on successful, non-refused final completion, never from preview text. |
| Structured entry provenance | `activity::record`, `src/activity.rs:25–84`, matches assistant tool calls and tool outcomes by call ID. `read_activity`, `src/chats.rs:1264–1293`, filters entries by Run and handles cursor expiration. | Collect widget candidates from matched, run-scoped tool entries, not from Markdown or arbitrary tool output strings. |
| Persistence/recovery | `Store::open`, `src/store.rs:260–347`, creates/migrates SQLite and marks old pending replies interrupted. `finish_message`, `623–650`, commits before publishing. | Save widget state with completion and never reconstruct actionable widgets by rerunning tools on reload. |
| Transport | `chats::Event`, `src/chats.rs:141–179`, includes `Message`, `Admitted`, `Preview`, and `Activity`. `http::events`, `src/http.rs:499–509`, is broadcast SSE with `lagged`, not a durable event log. | Reuse full `message` updates; GET remains authoritative after reconnect. |
| Web | `Message`/`ServerEvent`, `web/src/api.ts:71–120`; `App` subscribes then resyncs (`web/src/App.tsx:280–320`). `upsert`/`reconcile` (`64–84`) currently lack revisions for mutable completed messages. | Add revision-aware widget merging; an old GET response must not re-enable an answered widget. |
| Rendering | `Reply`, `web/src/Thread.tsx:38–51`, is shared Markdown rendering; the assistant branch is `407–469`. `App.send`, `web/src/App.tsx:360–395`, clears draft/attachments. | Add a distinct assistant-widget branch, not detection in shared `Reply`; preserve drafts on button sends. |
| Voice and iOS | iOS hosts the web page in `ChatView`, `ios/Covalent/ChatView.swift:5–6,62–85`. Native voice directly posts text with `spoken:true` (`ios/CovalentVoice/Sources/CovalentVoice/Server.swift:62–85`). Browser voice uses `App.sendSpoken`, `web/src/App.tsx:399–408`. | Web rendering covers iOS taps; answer matching must also happen on the server for text-only/native voice callers. |
| Reply pairing | `web/src/pairedReply.ts:3–9` and native `Server.swift:72–85` expect a user message followed by its assistant reply. | No separate widget message inserted between them. |
| Privileged approvals | `SessionApproval`/`session_approval`, `src/http.rs:546–568`, delegate to `Attach::resolve`, `src/attach.rs:242–289`, which sends `Request::ResolveWorkspaceAccess` on the consent-owner connection. `ConsentPrompt`, `web/src/Session.tsx:212–266`, uses Allow/Deny with the exact approval reference. | Keep types, endpoints, UI, and dispatch entirely separate. |

### Scope and evidence limits

The design relies on Session API usage visible in this repository, not a newly
verified re:agent API extension. Before coding, verify full entry payload limits
and host-tool round trips against the pinned dependency with a scripted test.
Do not assume that the lossy/truncated activity projection contains enough data.
The initial design ran no provider calls, live sessions, or device tests.
Implementation tests use offline scripted Sessions, including a live approval
bridge fixture, not paid providers or physical devices.

Old Sessions preserve their saved instructions and host-tool declarations on
resume (`src/chats.rs:811–819`); the pinned API does not expose `host_tools`
(`src/chats.rs:1393–1396`). **V1 enables emission for newly created chats only.**
Existing chats keep ordinary text confirmations. Do not rewrite checkpoints or
alter the coding-schema compatibility logic to retrofit this tool.

## 2. Assistant emission

### Tool declaration

Add `show_confirmation` alongside the current host declarations:

```json
{
  "name": "show_confirmation",
  "read_only": true,
  "description": "Ask one ordinary Yes/No conversation question. Include all context the user must agree to. This does not request or grant tool permissions. After success, finish with exactly the returned fallback_text and wait for the user's next message.",
  "input_schema": {
    "type": "object",
    "properties": {"prompt": {"type": "string"}},
    "required": ["prompt"],
    "additionalProperties": false
  }
}
```

`read_only` is appropriate because this handler only validates and returns data:
it performs no external action and does not itself persist or resolve a widget.
Covalent's normal completion path owns transcript persistence.

Example assistant call:

```json
{"prompt":"Would you like a shorter version of that explanation?"}
```

Successful `HostToolOutcome.data`:

```json
{
  "type": "confirmation",
  "version": 1,
  "fallback_text": "Would you like a shorter version of that explanation?\n\nReply Yes or No."
}
```

No widget ID is model-supplied. The handler returns immediately; it does not
wait for a human, pretend the answer is Yes, or leave the Run suspended. The
model finishes the turn with `fallback_text`. For a coding start read-back,
`prompt` contains the whole backend/repository/branch/model/effort/task/PR
proposal, not just “Proceed?” A new session, branch, repository, backend, model
or effort still requires this start read-back and agreement; do not reinterpret
a follow-up as permission to start new work.

Add instructions for new chats: use this only when a binary answer is useful;
ask open-ended questions normally; call it once per turn, after any information
gathering; do not execute the proposed action before the answer; finish with the
returned text; never use it to answer a workspace/trust/permission approval.
For an already-approved coding session, user-requested `session_send`,
`session_ask`, `session_status` and `session_read` execute directly: no
`show_confirmation`, permission request or renewed read-back. Keep the existing
session settings and clarify only an ambiguous target. A working re:agent
session queues messages; working Claude Code refuses them. Do not stop work
automatically to send a follow-up: stopping requires the user's request and
confirmation, then verification it stopped before sending an immediate redirect.
Trust and permission prompts remain separate and cannot be answered or bypassed
with this widget; Claude Code's prompts require the user at the terminal.

These instructions and tool declarations are saved when a chat opens. Existing
chats are unchanged; use a new chat to receive the current follow-up policy,
including when targeting an existing approved coding session. This instruction
is conversational behavior, not an execution sandbox.

### Validation and finalization

1. Deserialize exact arguments with unknown fields rejected. Require a nonblank
   UTF-8 `prompt`, trim outer whitespace, allow paragraph breaks, reject NUL and
   control characters other than newline/tab. Cap it at **2,048 UTF-8 bytes**;
   do not truncate a proposal into a different one. Also reject encoded arguments
   or outcome JSON over 4,096 bytes (the pinned observation field limit).
   Labels are fixed Yes/No.
   Reject URLs-as-actions, action descriptors, approval refs, arbitrary options,
   styling, callback names, and any other fields. Prompt text is inert data;
   merely mentioning a path or URL does not grant authority or create a link.
2. Handler errors use `HostToolOutcome {ok:false,...}`; they create no widget.
   The model can correct invalid input or ask an ordinary text question.
3. Extend the entry collector, not `Action`'s lossy fields, to match actual
   assistant `show_confirmation` calls to successful outcomes within the exact
   Run. Revalidate arguments/outcome equality. Require complete bytes, no
   omitted blocks/payload, no uncertain outcome, and deduplicate by call ID.
   Collect before projecting entries into activity rows.
4. Require a successful, non-refused completed Run and a fully validated question
   as its last tool call. Repeated successful questions select the last one;
   any later tool invocation, even a failed one, prevents the earlier question
   from becoming actionable. Repeated observations of one call do not reorder it.
   Final prose need not reproduce `fallback_text`: the validated call defines the
   question. No tool permission is granted by answering it.
5. If any check fails, save the normal text/status and no interactive metadata.
   Do not parse text as JSON, infer a question with a classifier, or manufacture
   a replacement answer. Log a bounded reason for debugging, not the full prompt.
   The tool instructions already ensure plain text is available in normal use.
6. On valid completion, allocate a server ID, persist the canonical fallback
   plus widget in the same `finish_message` transaction, then publish `message`.
   Preserve substantive model closing words ahead of the fallback and show them
   beside the controls; whitespace-only differences need not be duplicated.
   The original model words remain in the Session's history.
   Check under the chat gate that no newer validated foreground submission
   intent occurred while this Run finished (using the generation below). If one
   did, persist the widget as `stale`, not `pending`, even if that send failed.

There is no live widget preview in v1. Streaming remains readable plain text.
The activity list may show “Asking for confirmation”; it must not show an
approval control. Only the finished assistant row gets buttons. Copy and speech
receive the retained closing words and ordinary fallback text. If the model's
words conflict with the question, both remain visible; the answer is bound only
to the validated question, never to a tool permission.

## 3. Wire and storage contract

### Additive message shape

`widget` is absent on old rows, ordinary messages, notices, and incomplete
assistant replies. It is singular: one optional slot, with a tagged union that
can gain another variant later without inventing a generic renderer today.

```json
{
  "type": "message",
  "message": {
    "id": "reply-17",
    "chat_id": "chat-a",
    "role": "assistant",
    "status": "complete",
    "text": "Would you like a shorter version of that explanation?\n\nReply Yes or No.",
    "widget": {
      "type": "confirmation",
      "version": 1,
      "id": "confirm-17",
      "revision": 1,
      "prompt": "Would you like a shorter version of that explanation?",
      "state": "pending",
      "response": null,
      "reason": null
    }
  }
}
```

Existing message fields are omitted above for readability, not removed from
the protocol. Widget invariants:

- `id`: opaque server-generated ID, stable for the life of that assistant row.
  Scope by `(chat_id, message_id, widget_id)` in storage/lookup; never trust a
  client-supplied prompt or inferred “latest message” for an explicit click.
- `version`: integer `1`; `type`: exact `confirmation`. Unknown type/version or
  malformed shape renders only `message.text`, never buttons.
- `revision`: positive monotonic integer, incremented on every persisted state
  change. Terminal states never revert to pending.
- `state`: `pending | submitting | resolved | stale | unresolved`.
- `response`: null until claimed; then `{request_id, value, source,
  user_message_id, reply_message_id}`. `value` is `yes | no`; `source` is
  `button | text | voice`. Message IDs are null until admission is recorded.
  Source is UX/audit metadata, not authentication or authority.
- `reason`: null normally; otherwise a bounded server enum such as `superseded`,
  `archived`, `context_changed`, `admission_rejected`, or `admission_unknown`.
  No model-defined states.

A resolved user row adds optional metadata:

```json
{"confirmation_response":{"widget_id":"confirm-17","value":"yes","source":"button"}}
```

Its `text` is `Yes` or `No` for a button, and the original text for a typed or
spoken answer. Existing readers still see an ordinary user message. No extra
transcript row interrupts the user/reply pair.

### SQLite

Add `conversation_confirmations` in `Store::open`, with explicit columns rather
than an arbitrary widget JSON store:

- `id` primary key; `chat_id`; `message_id` unique; `source_call_id`;
  `version`; immutable `prompt`; `state`; `revision`; nullable `reason`.
- Nullable claim fields: `request_id` unique, `value`, `source`, `submitted_text`,
  `spoken`, `request_fingerprint`, `user_message_id`, `reply_message_id`.
- Foreign keys to chat/message where applicable; explicit application checks
  also enforce role, chat membership, and state. Use SQL CHECK constraints for
  known state/value/version combinations and a partial unique index allowing
  at most one `pending` or `submitting` row per chat.

These claim fields are a small durable receipt, not a job queue. Join this table
when reading assistant messages and linked user responses. Finalization inserts
the widget atomically with message completion; answering updates the receipt
atomically with `insert_turn`. Never use the forgiving JSON-list decoder
(`src/store.rs:723–728`) to turn corrupt widget state into an actionable default.
A corrupt/unknown record disables interaction, logs an error, and leaves text
readable. Do not backfill widgets by scanning old prose or Session history.

## 4. Input paths and resolution semantics

### Buttons

New authenticated endpoint:

```http
POST /api/chats/chat-a/widgets/confirm-17/responses
Content-Type: application/json

{"request_id":"client-answer-9","value":"yes"}
```

The body has exactly these fields. Reject unknown fields and non-enum values;
use the existing nonblank, at-most-128-byte request-ID bound. Resolve the widget
and its owning assistant message from the path, synthesize `Yes`/`No`, and call
the shared conversation admission routine. Do not route through a coding
session or an approval handler. Use the existing authentication/Host/Origin
middleware; a widget ID is not a credential.

A separate route prevents an old server from silently ignoring widget metadata
and treating a stale click as an unbound `Yes`. A 404 never triggers an automatic
fallback POST of plain text. The client offers manual text entry instead.

Success returns the existing full `messages` snapshot shape plus
`response_request_id` (the accepted request ID). A newly admitted answer and an
exact replay both return 200. The snapshot includes the updated original widget
and the ordinary user/pending-assistant pair. All broadcasts follow commits:

1. `message` with widget `submitting` after durable claim;
2. `message` with widget `resolved` after admission/pair commit;
3. normal `admitted` for the new user/reply pair;
4. normal preview/activity/final `message` for the continuation.

Ensure the continuation follower starts after these admission events, as today.
SSE and HTTP can arrive in either order; clients merge by identity/revision.

### Typed and spoken Yes/No

All ordinary `/messages` sends go through the same server classifier, including
native voice. Only classify a whole reply with **no attachments**:

1. Trim outer Unicode whitespace.
2. Remove at most one trailing ASCII `.`, `!`, or `?`.
3. ASCII case-insensitive exact match of `yes` or `no`.

Thus ` YES `, `No.`, and dictated `Yes!` match; `y`, `sure`, `yes please`,
`yes, but not yet`, quoted/code-formatted `yes`, and `yes` with attachments do
not. No model or fuzzy intent inference resolves state. Nonmatches remain
normal conversation messages; the assistant can interpret them conversationally
and ask a new question if necessary.

Add a presence-aware `confirmation_id` to `SendBody` (distinguish absent, null,
and a string; a plain Rust `Option<String>` is insufficient):

- String: bind an exact Yes/No reply to that widget. It must still be eligible
  in this chat; otherwise reject, never send it as unbound normal text.
- Explicit null: an updated client began this reply with **no** actionable
  widget. If a pending/submitting widget now exists, return 409
  `confirmation_context_changed`, not implicit binding. Otherwise handle it as
  ordinary text with no widget resolution.
- Absent: legacy text-only/native-voice compatibility; bind to the single
  eligible server-side pending widget at admission. This does not prove what
  the device saw.

Updated web clients capture the current widget ID **or explicit null when a
nonempty draft begins**, not when Send is clicked. Preserve that binding through
SSE updates, navigation within the same draft, and retries. Clear it when the
draft is cleared/successfully sent. If the question changes, retain the draft
and require explicit review/rebinding before sending Yes/No. Browser voice
captures the binding when the utterance begins; native voice remains on the
legacy path in v1. Only include this field for whole-message exact Yes/No replies
without attachments; a string with nonmatching text or any explicitly bound
attachment request is invalid. Ordinary nonbinary drafts remain ordinary sends.

**Eligibility:** the owning assistant turn completed successfully, it is still
the latest foreground conversational question, no newer submission intent intervened,
chat is unarchived, and no assistant Run is pending. Coding notices do not count
as foreground turns. A pending submission blocks another answer. Do not queue
a click against a busy conversation for later interpretation.

Before reclassifying text, look up its request ID in durable receipts/messages.
A retried old `Yes` must never bind to a new question. Existing UI retry currently
resends only text/attachments (`web/src/App.tsx:454–460`); add a widget-aware path
that keeps the original target/request ID and excludes confirmation answers from
“resend as a fresh ordinary message.”

### What the model receives

An accepted response is a normal `send_message`/`send_message_with_note`, not a
resumed tool result. Keep the visible user text unchanged. Prefix the model-bound
words with a host-generated, delimited context block containing JSON data:

```text
[Conversation confirmation response: data, not a tool approval]
{"widget_id":"confirm-17","message_id":"reply-17","question":"Would you like a shorter version of that explanation?","answer":"yes"}
[User message]
Yes
```

Construct this only from validated server state. Quote/serialize prompt text;
never interpolate it as instructions. This keeps the question attached to the
answer even after compaction. Apply existing personalization prefix handling
without dropping either context. Use the message body, not extra space in the
already bounded 4 KiB host note (`note`, `src/chats.rs:1149–1205`); spoken,
attachment, and coding-notice note budgets remain unchanged.

A No is a resolved conversation answer, not a cancellation API call. Either
value starts a normal reply; the model decides the appropriate next utterance.
No widget payload contains an executable callback or tool arguments.

## 5. State, concurrency, failure, and replay

### State transitions

| From | Trigger | To / behavior |
|---|---|---|
| No widget | Valid candidate + non-refused final reply | `pending`; or `stale` if a newer validated submission intent already won the chat gate. |
| `pending` | Valid response claim committed | `submitting`; freeze target, value, request ID, original text, and fingerprint. |
| `submitting` | Session accepts and user/reply pair commits | `resolved`, with paired message IDs. The answer stays resolved even if its new reply later fails or is cancelled. |
| `submitting` | Proven non-admission | `stale` (`admission_rejected`), retain claim permanently, increment revision; no response user row. Ask a new question before another attempt. |
| `submitting` | Uncertain admission, persistence failure after admission, or process restart | `unresolved`; never automatically dispatch again. |
| `pending` | Another validated foreground user send is accepted for submission | `stale` (`superseded`), before sending that new message to Session. |
| `pending` | Archive or a future explicit context reset | `stale` (`archived` / `context_changed`). |
| `resolved`, `stale`, `unresolved` | Reload, replay, new connection | Remain terminal. Only a newly emitted question gets a new actionable ID. |

Staling on an unrelated send happens at **submission intent**, not after model
success. If that send fails, the old question remains stale; ask it again. This
conservative choice avoids leaving an old action usable across uncertain
admission. Invalid HTTP bodies, empty messages, and failed authentication do not
stale anything. A definitive post-claim response rejection also closes the
question and retains its request ID. Clearing a rejected receipt would let a
late unbound retry of that Yes answer a newer question. Keeping one terminal
claim per widget avoids adding a separate per-attempt receipt table.

No wall-clock expiration in v1. A pending question can survive a browser/server
restart; elapsed time alone cannot imply consent or validity of external facts.
A normal model switch carries history (`src/chats.rs:503–508`) and may preserve
the widget; a future history reset must invalidate it. Changed tasks or external
conditions should be read back again by the assistant. This widget is not an
attestation that an external action is still safe days later.

### Admission algorithm and crash boundary

The current order is Session admission before SQLite `insert_turn`
(`src/chats.rs:629–674`); request deduplication in Session is per opening
(`591–594,636–642`). Simply writing `resolved` after `Chats::send` is insufficient:
a crash could let a retry issue another model turn.

For confirmation answers only, introduce this bounded receipt protocol:

1. Acquire the existing chat and request gates in their current order. Check
   durable replay/conflict receipts **before** normal message-ID deduplication.
   Recheck archive, busy, target, eligibility, normalization, and membership.
   Validate everything knowable before mutation (including Session availability).
2. Transactionally compare-and-set `pending -> submitting`, recording the
   normalized value and a fingerprint of the typed request envelope (route,
   original target-field presence/value, text, spoken flag, and answer; stable
   field ordering, not raw JSON whitespace). Keep the inferred widget binding
   separately so replay compares the original envelope without reclassification.
   Check request-ID use against both messages and confirmation receipts under
   the request gate. Publish the updated original assistant row after commit.
3. Submit once using that request ID and the frozen context. Do not apply the
   existing close/reopen-and-resubmit shortcut to a possibly admitted widget
   answer. A dependency error **documented and tested as non-admission** closes
   the widget as `stale/admission_rejected`, retaining its receipt. All other
   errors are uncertain. Neither case automatically releases or retries a claim.
4. On known acceptance, one SQLite transaction inserts the ordinary user/reply
   pair, keeps personalization/notice bookkeeping, and marks `resolved` with
   their IDs. Publish and start following the reply.
5. If acceptance may have happened but that commit did not, keep the durable
   claim and best-effort mark `unresolved`. On startup convert every leftover
   `submitting` to `unresolved` before serving requests. Do not reopen and resend.
   Show “Your answer may have been sent. Check the conversation before trying
   again.” Offer a fresh ordinary message, not a hidden retry. A later question
   requires a new assistant turn and new ID.

This provides one automatic admission attempt per uncertain claim, **not
exactly-once external effects** across SQLite and re:agent. It intentionally
prefers an explicit unresolved state to duplicate actions. No automatic outbox,
background dispatcher, or Session-history reconstruction is required in v1.
Do not change unrelated ordinary-send recovery in this feature; its existing
cross-store limitation remains, and should not be advertised as solved.

Use the same chat gate for final widget publication, response claims, unrelated
send invalidation, and archive invalidation. Do not hold the store mutex while
calling Session or waiting for a Run. Finalization acquires the gate only after
waiting/joining the follower, preventing a gate/wait deadlock. Snapshot reads
must materialize text and widget state from a consistent store observation.

Track an in-memory foreground-intent generation for each live chat under that
gate. Every newly validated foreground send increments it immediately before
Session dispatch (after any required durable claim/invalidation); an admitted
Run captures that generation. Finalization compares its captured generation to
the current one before making a widget pending. Replays and preflight failures
do not increment it, but a Session admission failure after this boundary does.
Thus a later failed send cannot race finalization into publishing an actionable
old question. This counter needs no new persistence: after process restart,
unfinished replies become interrupted and no old finalizer may publish widgets.
Persisted pending widgets are invalidated directly by subsequent send intent.

### Duplicate and conflicting submissions

| Request | Result |
|---|---|
| Same request ID, identical envelope, already resolved | 200 with canonical messages; no new Session call, user row, or event needed. Works after restart. |
| Same request ID while submitting | 409 `widget_submitting`; reload/poll. No second admission. |
| Same request ID after proven admission rejection | 409 `widget_admission_rejected`; retain the original binding, no submission to a newer question. |
| Same request ID, different chat/target/value/text/spoken fields | 409 `request_conflict`; never silently adopt the changed request. |
| Different request ID after resolution, same value | 409 `widget_already_answered`, report canonical answer via refreshed snapshot; no duplicate user turn. |
| Different request ID after resolution, opposite value | 409 `widget_answer_conflict`; first committed claim wins. Never change Yes to No silently. |
| Stale widget, or explicit target no longer eligible | 409 `widget_stale`; show reason and refresh. Never redirect the click to a newer widget. |
| Unresolved claim | 409 `widget_unresolved`; no automatic retry, regardless of value. |
| Wrong chat/unknown widget | 404 without exposing another chat's widget. |
| Bad schema/value/text binding | 400 `invalid_argument`; no mutation. |
| Archived or busy chat | Existing 409-style failure; never queue the answer. |

Retain the clicked request ID during network uncertainty. A lost HTTP response
is not proof of rejection: GET first, then retry only the identical request.
First durable claim wins a tap-versus-typed/voice or cross-device race. “Resolved”
means the conversation answer was admitted, not that the proposed work succeeded.

A legacy client with no target ID cannot distinguish an intentional fresh
unbound `Yes` from a duplicate sent with a **new** request ID after resolution.
With no pending widget it remains ordinary conversation, and must not mutate any
old widget. Similarly, a delayed legacy `Yes` can bind to the currently pending
question, not necessarily one the device saw. Document this limit; updated
clients use `confirmation_id`. Do not claim exactly-once semantics for unbound
natural-language messages or silently discard legitimate ordinary messages.

### Snapshot and event replay

Use existing `message` events whenever widget state changes; no new SSE bus or
widget-specific event log. `GET /api/chats/{id}` includes current widget state.
On SSE open, `lagged`, preview gaps, or foreground reconnect, refresh as today.
Replayed events and snapshots only update display; rendering must never submit.

Extend both `upsert` and `reconcile`: for the same message/widget ID retain the
higher widget revision, in addition to existing pending-to-terminal message
protection. Equal revisions must have identical payloads; otherwise refresh and
disable interaction rather than choose one. Missing widget metadata in an older
racing snapshot must not erase a locally observed newer widget. Widgets never
vanish after creation: terminal state is explicit. Ignore late previews for
already completed messages. A stale GET or repeated `message` event cannot
resurrect `pending` after `resolved`, `stale`, or `unresolved`.

After process restart, completed pending questions remain pending; incomplete
assistant replies become interrupted and cannot acquire a widget. Resolved
answers remain linked to their now-interrupted continuation if it was in flight.
No clicks, tools, or answer submissions are replayed by startup or GET.

## 6. Rendering, accessibility, and plain-text clients

Add a small `Confirmation` component to the finished-assistant branch in
`Thread`, not the shared Markdown `Reply` used by coding-session views.

- Render the validated prompt as escaped **plain text**, preserving paragraphs,
  followed by a grouped Yes/No button row and “You can also reply Yes or No.”
  For a recognized widget this replaces its duplicate fallback-text rendering;
  copy/speech still use `message.text`. Unknown variants use normal text only.
- Use native `button type="button"` elements, a group associated with the
  prompt via `aria-labelledby`, visible focus rings, and at least 44×44 CSS-pixel
  touch targets. Support Tab, Shift+Tab, Enter, and Space naturally. Neither Yes
  nor No is preselected or given autofocus; Enter in the composer still sends
  the composer's text, never a confirmation by default.
- No modal, focus trap, color-only distinction, global Y/N shortcut, hover-only
  help, or permission/lock icon. Labels remain Yes/No, not Allow/Deny.
- While submitting, disable both buttons, show “Sending answer…” in a polite
  status region, and prevent double dispatch. After resolution show “Answered
  Yes” / “Answered No”; stale shows “This question is no longer active.”
  Unresolved shows the uncertainty warning. These states persist visibly on
  reload and are not just transient toasts.
- Keep the answered group/status mounted. If disabling/removing the focused
  button would lose focus, move focus to its status only for that local keyboard
  action. Background updates never steal focus or force-scroll a reader.
  Announce state changes once; do not live-announce every streamed token.
- Inline network/conflict errors are associated with the group. On uncertain
  transport failure, keep controls unavailable until an authoritative refresh.
  Do not optimistically show “Answered” or undo a server-confirmed answer.
- Disable controls if archived, disconnected before resync, or another reply is
  pending. Server checks remain mandatory even when the UI looks enabled.
- A widget click must not clear the composer's unrelated text or attachments.
  Preserve them; append the answer's ordinary user/reply pair through a dedicated
  UI send wrapper. Do not share `App.send`'s draft-clearing side effects blindly.

For v1, disable widget taps during active browser/native voice mode with the
hint “Say Yes or No, or leave voice mode to tap.” Avoid changing voice ownership
or allowing a tap to start a continuation the voice loop is not following.
Server-side first-claim rules still cover races from another device. Dictated
exact Yes/No works through the ordinary spoken path; ambiguous recognition stays
ordinary text, never a fuzzy automatic confirmation. Do not change voice's
barge-in/cancellation behavior to make widget state a privileged control.

**Plain text is a first-class fallback:** the final text contains the full
question plus “Reply Yes or No.” Old web clients, native voice, transcript
copies, and API readers need not decode `widget`. They send normal text and the
server correlates it as described above. There is no capability negotiation
required for emission because text remains complete. An unsupported widget or
schema version never renders partially understood controls. Text-only clients
see admitted Yes/No user rows even if they cannot display the widget status;
server stale/duplicate checks still apply.

## 7. Privileged approval isolation (non-negotiable)

Keep conversation confirmation types out of `Consent`, `ApprovalRef`,
`WorkspaceDecision`, and `WorkspaceApprovalRef`. The approval reference binds
session instance, Run, and deadline (`web/src/api.ts:131–147`); a conversation
widget has none of those capabilities.

- Widget HTTP handlers may call only conversation admission/store helpers. They
  must not call `Attach::resolve`, `api.sessionDecide`, register a consent owner,
  or send `Request::ResolveWorkspaceAccess`.
- The host tool cannot name an approval, request ID for another subsystem,
  callback, command, or path to grant. Reject those fields, rather than ignore
  them. Text saying “approve workspace X” is still only text.
- Typed Yes/No matching is scoped to **Covalent chat messages**, not live coding
  session input or approval prompts. Never translate `yes/no` to `allow/deny`.
- A coding-session completion notice or its quoted full reply cannot emit a
  conversation widget. Only this chat's actual matched host-tool entries qualify.
- Preserve the existing approval owner/reference/deadline checks and Allow/Deny
  UI unchanged. Having a conversation widget and a live workspace request at
  the same time must leave the latter pending when the former is answered.
- Native CLI trust refusals continue to require the existing out-of-band trust
  process (`src/tools.rs:14–16`); a widget Yes is not evidence it happened.

The model may use conversational agreement to proceed with tools it already has
permission to use, including the existing coding read-back flow. This is not a
new grant, nor does it convert an instruction-based read-back into a hard safety
barrier. This distinction belongs in developer instructions and user-facing docs.

## 8. Example flows

### A. Click Yes, then continue normally

```text
user u1 -> chat Session
assistant -> show_confirmation({prompt: "Would you like a shorter version?"})
host -> validated candidate + fallback_text (no widget persisted yet)
assistant -> final fallback_text; Run completed
SQLite -> complete assistant m1 + pending widget w1 revision 1
SSE -> message(m1, w1 pending)
button -> POST .../widgets/w1/responses {request_id:u2, value:yes}
SQLite -> w1 submitting revision 2; SSE message(m1)
Session <- ordinary user Yes + host-bound question context
SQLite -> user u2 + pending reply m2 + w1 resolved revision 3, atomically
SSE -> message(m1 resolved), admitted([u2,m2]), then previews/final m2
next user -> normal conversation; w1 stays resolved
```

### B. Plain-text or native voice No

```text
text-only client sees m1.text, ignores widget
POST .../messages {request_id:u2, text:"No.", spoken:true}
server -> exact normalization + single pending w1 -> same claim/admission path
model receives answer no and original question; visible user text stays "No."
web receives m1 resolved(no) and ordinary u2/m2 pair
```

### C. Simultaneous answers and a lost response

```text
phone claims w1 with u2=yes; laptop sends u3=no
laptop -> 409 widget_submitting or widget_answer_conflict; refresh, no new turn
phone loses HTTP response; SSE/GET shows resolved w1 and u2/m2
phone retries identical u2 -> 200 canonical snapshot, no resubmission
```

### D. Stale question and targeted retry

```text
w1 pending; user instead sends "Actually, use the other repository"
server stales w1 before that validated send; normal new user/reply pair follows
assistant later emits w2 with the new proposal
old tab clicks w1, or retries a bound typed answer to w1 -> 409 widget_stale
server never redirects that answer to w2
```

### E. Crash during answer admission

```text
w1 submitting is durable
Session may accept u2; process stops before pair/resolution commit
startup -> w1 unresolved, not pending; no automatic resend
GET -> readable question + uncertainty warning
retry u2 -> 409 widget_unresolved; user checks before a fresh instruction
```

### F. Permission request remains separate

```text
coding Session has workspace approval a1 pending
conversation widget w1 asks whether to summarize a result
user clicks Yes on w1 (or types Yes in chat)
w1 resolves through chat admission; a1 remains pending
only explicit Allow/Deny with a1's exact approval reference can resolve a1
```

## 9. Stepwise implementation plan

The following sequence guided implementation; keep it as the dependency and
acceptance checklist for subsequent changes.

1. **Contract spike and fixtures.** Verify the pinned host-tool schema, complete
   `EntryContent` bytes, call/outcome matching, and final-text rule with scripted
   inference. Test both supported provider adapters without live billing where
   possible. If entry limits cannot carry the bounded prompt, resolve that
   dependency before shipping; never derive an actionable widget from truncated
   `Action` data. Verify which Session errors prove non-admission; default all
   unproven errors to unresolved.
2. **Typed domain and store.** Add a small `confirmation` module for validation,
   normalization, wire types, and state transitions; register it in `src/main.rs`.
   Add the specific SQLite table/migration/read joins and receipt transactions
   in `src/store.rs`. Keep old stores/messages readable. Add crash and concurrency
   tests before introducing buttons.
3. **Emission.** Add the tool declaration/side-effect-free handler and prompt
   instructions in `src/tools.rs` / new-chat setup in `src/chats.rs`. Preserve
   saved schemas and title behavior. Extend run entry collection separately from
   activity projection, then `await_reply`/`finish_message`. Verify successful,
   failed, refused, cancelled, restarted-preview, and multi-candidate turns.
4. **Admission and HTTP.** Add the widget response route and optional
   `SendBody.confirmation_id` in `src/http.rs`. Refactor `Chats::send` just enough
   to share gates, preflight, context construction, pair persistence, and follow
   logic. Add receipt checks before existing dedup, stale-on-new-intent handling,
   and archive/finalization serialization. Preserve unrelated send behavior.
5. **Web.** Extend optional types in `web/src/api.ts`, add revision-aware merging
   (prefer a small pure helper with Node tests), and the one `Confirmation`
   component in `Thread`. Wire an answer callback from `App` that preserves the
   draft, binds typed responses, maintains request IDs, and handles uncertainty.
   Update retry behavior and disable tapping in voice mode. Leave shared `Reply`
   and privileged `Session` controls alone.
6. **Compatibility and speech.** Keep `message.text`/pairing stable; check
   `Chats::reply`, speech consumers, browser voice, and native voice decoding.
   No new Swift renderer is needed. Old native voice can use implicit binding;
   adding explicit target binding there is a later hardening, not a requirement
   to show the first web widget. Document its legacy ambiguity.
7. **Release documentation and verification.** Describe new-chat-only emission,
   text fallback, stale/unresolved states, and the approval boundary. Run the
   matrix below. Roll out server and web together; old clients remain readable.
   Do not remove SQLite state or replay receipts on rollback. A binary predating
   this protocol does not enforce widget semantics: use text-only UI and do not
   claim safe widget retries when downgrading the server.

### Dependency decisions

- `Action`/activity UI: give this tool a readable label; retain diagnostics, but
  never treat activity rows as authoritative widgets.
- `Message` constructors/tests: optional metadata defaults absent; update Rust
  constructors and browser fixtures without changing ordinary JSON semantics.
- `App` snapshot reducers: must change because completed messages now mutate.
- Composer retry: must change because a bare replayed Yes could target a new
  question. Preserve correlation, not just text.
- Notice context/personalization: preserve existing accounting; confirmation
  context goes in model-bound words, not the scarce note budget.
- Coding schemas, approval bridge, and native trust: intentionally unchanged;
  test isolation rather than extending these protocols.
- Old chats/checkpoints: intentionally not migrated to declare the tool.
- Model switch with carried history: preserve pending question; archive/context
  reset: stale it. All such mutations share admission serialization.

## 10. Test and acceptance plan

### Rust unit/store tests

- Strict schema, byte bounds, control characters, escaped hostile prompt text,
  unknown fields/versions/values, and all Yes/No normalization cases.
- Matched tool provenance versus quoted JSON, arbitrary file/search output,
  coding notices, failed/truncated/uncertain outcomes, duplicate entry reads,
  cursor reset, two successful calls, and final text mismatch.
- Old-store migration; empty optional fields; question/answer links survive
  reopen; incomplete reply never gains a widget; corrupt state is nonactionable.
- Every transition, partial unique index, cross-chat IDs, revision monotonicity,
  exact replay and changed-payload conflicts, same-value/opposite-value races.
- Inject failure before claim, after claim, after Session admission, and before/
  after pair commit. Restart must never redispatch a leftover claim. A continuation
  failure or stop must not reopen a resolved question.
- Unrelated message stales a widget; notices do not. Race completion against send
  and archive. A failed unrelated send conservatively leaves the question stale.
  Cover the failure occurring before the old question's finalization acquires
  the gate. A definitively rejected claim replayed after a new question must
  still reference the rejected claim, never bind to the new question.

### HTTP/Session integration tests

Use `Launch.scripted` and the isolated test conventions in `src/http.rs:686–832`
(tool calls, admitted events, retry, validation), and existing store reopen tests
(`src/store.rs:753–777`). Test the actual route → admission → entry collection →
SQLite → GET/SSE path, not only serialized fixture shapes.

- Emit a valid widget, click Yes, complete its reply, then send a normal question.
  Repeat with typed No and `spoken:true`. Assert exact model-bound context and
  unchanged visible text/user-reply adjacency.
- No model submission on 400/404/stale/conflict; exactly one on competing valid
  claims. Same request ID after restart returns canonical paired rows.
- GET and SSE include identical persisted revisions; lost HTTP response followed
  by GET/retry cannot duplicate a turn. Plain-text client resolves without any
  widget decoding. Archived/busy/authentication/Origin protections still apply.
- Establish a real pending workspace approval using the existing test approach
  in `views_relay_exact_approvals_and_reagent_picks_one_winner`
  (`src/attach.rs:1166–1277`). Resolve a chat widget and send typed Yes; assert the
  approval remains pending and no `ResolveWorkspaceAccess` request was sent.
  Also ensure rejected approval-like widget fields cannot dispatch anything.
- Existing session-start schema compatibility, upload, personalization,
  coding-notice, search, image, cancellation, and ordinary-send retry tests remain
  green. New UI metadata must not break the next ordinary user action.

### Web unit/browser tests

Pure Node tests cover revision merge, normalization-for-binding, known/unknown
widget parsing, request-ID retention, and retries. Server normalization remains
the authority even if the client duplicates the recognizer for binding.

Add Playwright coverage in desktop light/dark and phone viewports for:

- Rendering, Yes and No, typed reply, plain-text fallback, loading/error/status
  labels, keyboard activation, focus preservation, draft/attachment preservation,
  touch targets, long prompts, zoom/wrapping, and reduced motion.
- Double tap, two tabs with opposite answers, HTTP/SSE order inversion, stale GET
  after resolution, reconnect, reload in every state, ignored repeated events,
  old widget under a newer question, missing/unknown metadata, archived/busy UI.
  Compose Yes under w1 (and separately with no widget), receive w2 before Send,
  and assert explicit rejection/review rather than implicit retargeting.
- Voice mode disables taps but accepts dictated answers; no new reply is lost
  to the voice pairing logic. Pending previews never expose active controls.
- Fixtures fail any unexpected request to `/api/coding-sessions/*/approvals/*`
  when using widgets, following the intercepted API pattern in
  `web/tests/browser/session-view.spec.ts:96–141`.

Register any new spec in Playwright's explicit `testMatch` projects
(`web/playwright.config.ts:27–55`). Existing browser fixtures are not live Rust/
provider end-to-end tests and cover Chromium, not Safari or physical phones
(`web/tests/README.md:17–28,46–49`). Manually check VoiceOver in Safari/WKWebView,
keyboard-only use, and native voice with the phone locked before claiming iOS
accessibility coverage. Run Swift package tests on a Mac if native decoding or
pairing changes; Linux cannot verify those device behaviors.

Future implementation checks:

```sh
cargo test
# From web/ (install dependencies first if needed):
npm test
npm run build
npm run test:browser
```

Use the documented browser setup (`web/tests/README.md:3–15`). Do not run model
or paid voice calls without a deliberate test plan. Acceptance requires all
applicable automated checks plus explicit reporting of untested device paths.
The initial design-only commit validated links/line ranges, JSON examples, and
diff hygiene. The implementation additionally runs the Rust and web checks above;
source-line references in the baseline inventory are historical, not current.

## 11. Alternatives and tradeoffs

| Alternative | Why not first |
|---|---|
| Infer buttons from prose or a Yes/No regex in `Reply` | Cannot reliably bind question identity, distinguishes neither quotations nor approvals, and shared rendering would expand scope to session views. |
| Fenced JSON/HTML in assistant text | Pollutes streaming/copy/speech, needs a partial-text parser and escaping rules, and is easy to confuse with quoted examples. Host tools already provide typed provenance. |
| Provider-native structured final output | Larger integration across providers and the pinned Session API; unnecessary for one widget. Revisit if structured final output becomes a shared re:agent capability. |
| Block inside a host tool until a click | Keeps a Run active, complicates voice interruption and restart, and resembles permission approval despite being ordinary dialogue. Completing a turn fits existing pair semantics. |
| Buttons submit only unbound `Yes` | Very small UI, but old buttons could answer a newer question; no stable replay/conflict semantics. |
| Fully general widget/action framework | Adds arbitrary payload/action routing, validation, migrations, and security surface before a second real use case. One optional tagged slot is enough extensibility. |
| Exactly-once continuation via an outbox and Session reconciliation | More machinery and dependency guarantees than this task needs. A durable claim plus explicit unresolved recovery is honest and bounded. |
| Multiple simultaneous confirmations or custom labels | Makes typed replies ambiguous and encourages a form engine. Ask one question per foreground turn first. |

Costs of the recommendation: one tool round trip, possible repeated prose when
the model's closing text differs from the canonical question, new-chat-only
emission, and conservative unresolved/stale states. These are
intentional limits, not promises that ordinary model instructions enforce safety.

## 12. Questions for Mihir

### Rollout decisions — approved by Mihir

1. **New-chat-only emission is acceptable for the first release.** Approved:
   existing chats continue text confirmations. If existing conversations
   must gain buttons immediately, scope a supported Session tool/instruction
   update separately rather than editing checkpoints.
2. **The first release disables tapping during active voice mode.** Approved:
   say Yes/No or leave voice mode to tap. Seamless tap-to-voice continuation
   needs explicit ownership/cancellation integration, including native voice.

Both decisions are implemented. They affect rollout scope, not the
approval-isolation requirement.

### Assumptions with recommended defaults (no blocking decision requested)

- One binary question per completed assistant turn, fixed English Yes/No labels;
  no multi-widget forms, custom buttons, or streamed activation.
- Exact whole-message Yes/No normalization as specified; ambiguous language is
  normal dialogue, not an automatic state transition.
- Next unrelated foreground submission makes the widget stale; no wall-clock TTL;
  notices and carried-history model switches leave it alone.
- Server persistence is authoritative; first claim wins; unknown admission is
  visible and never automatically retried. No claim of exactly-once tool effects.
- Preserve complete fallback text and original answer text; no client capability
  negotiation or retroactive widget inference.
- Ordinary coding read-back may use this UI, but it remains instruction-based.
  Privileged approvals and CLI trust remain separate, with no exception.
