# Declarative question widgets

## Decision and scope

Implement `show_widget` in **Covalent**, through re:agent's existing application
host-tool API, not in re:agent's built-in tool registry. No dependency bump is
needed for embedded chat Sessions. The pinned host decoder walks typed
`properties`/`items` rather than resolving `oneOf`; the tool schema supplies a
typed property superset for decoding plus strict `oneOf` branches. Covalent's
validator remains authoritative for component-specific fields and all limits.
Offline HTTP tests exercise the actual pinned host-tool round trip, including
nested groups, rather than only calling the validator directly.

Investigation baseline: `src/tools.rs` declares and dispatches
`show_confirmation`; `Launch::chat_options` and `Chats::attach` in
`src/chats.rs` supply host tools and their callback to embedded re:agent.
`src/confirmation.rs` verifies authoritative tool call/result pairs, and
`src/store.rs` owns durable question/answer receipts. Rendering is in
`web/src/ConfirmationPanel.tsx` and `web/src/Thread.tsx`. Covalent also owns browser
and native voice admission. These are application concerns, not general
re:agent capabilities.

Backend means execution runtime, not model provider: a Claude model running
through embedded re:agent may use the tool; **Claude Code may not**. Backend-gated
host declarations admit only `re:agent`. Claude Code sessions are started through
reactor (`src/coding.rs`), with no host tools. Titles remain tool-free. New chats get the declaration; existing
Sessions retain their saved declarations on resume, as with `show_confirmation`.
Create a new chat to use this tool rather than rewriting old checkpoints.

**Detached coding Sessions are a separate boundary.** reactor
(`src/coding.rs`) runs `covalent reactor-seat` in another process;
`src/attach.rs` follows its Session socket. It does not install application host
tools. This change enables embedded Covalent chat Sessions, not arbitrary CLI
or detached coding Sessions. Extending that boundary would require an explicit,
opt-in re:agent host-tool bridge: declare tools at serve launch, register an
authenticated single host owner, deliver call ID/arguments/cancellation to that
owner, return correlated outcomes, and fail closed when the owner disconnects.
The socket must preserve full run-scoped call/result observations and saved
schema identity, without advertising tools to ordinary CLI Sessions, children,
or other backends. Covalent would then need to persist/render coding-view
questions and route answers through that Session's ordinary SendMessage path.
No such upstream protocol is assumed or silently enabled here.

## Contract

`show_widget` describes an ordinary conversation question, never a permission
request or executable action. It returns validation errors immediately so the
agent can retry. On success it returns `fallback_text`; the agent finishes with
exactly that text and waits. The user's answer arrives in the **next user turn**,
not as a suspended tool result.

Requested follow-ups on an existing, already-approved coding session execute
`session_send`, `session_ask`, `session_status`, or `session_read` directly;
neither `show_confirmation` nor `show_widget` should add another read-back.
New session starts and user-requested stops still require confirmation. This
keeps the default branch's follow-up policy intact with richer widgets enabled.

Example tool arguments:

```json
{
  "spoken": "Which environment should I use: staging or production?",
  "components": [
    {
      "type": "single_choice",
      "id": "environment",
      "label": "Environment",
      "options": [
        {"value": "staging", "label": "Staging"},
        {"value": "production", "label": "Production"}
      ]
    }
  ]
}
```

Fixed components: `text` (`text`), `buttons`, `single_choice`, `multi_choice`
(`id`, `label`, `options`), `text_input` (`id`, `label`, optional `default_value`),
and `group` (`label`, `components`). Options contain only `value` and `label`. All form
fields are required. Groups use one fixed presentation; the model cannot
specify CSS, colors, HTML, URLs, scripts, event handlers, arbitrary layout,
network requests, or tool actions. Text is rendered as escaped React text.

For example, `{"type":"text_input","id":"branch","label":"Branch","default_value":"main"}`
starts the text box with `main`. The model should supply a sensible value supported
by the conversation when available, not a placeholder or an invented fact; otherwise
omit `default_value`. Defaults are optional nonblank strings with the same 2,048
UTF-8-byte and control-character bounds as text answers, and count toward the
4,096-byte spec limit. They are accepted only on `text_input`, including in groups.
Existing specs without defaults still start empty. Multiline defaults use a
multiline text box so no line breaks disappear from the displayed suggestion.

Defaults initialize editable form state once per widget, not on every snapshot or
SSE update. Users can keep, edit, or clear them; clearing leaves a required field
empty rather than restoring its default. Submission still requires an explicit
user action and complete valid answers. Durable receipts override suggestions
when displaying submitted answers, including after reload. Reloading an unanswered
form starts again from its defaults, not any unsaved edits, as with other form
state. Defaults do not fill missing fields in typed/voice answers or change the
spoken fallback. No storage migration or widget-version change is needed. Existing
re:agent Sessions retain their saved tool declarations; create a new chat to expose
the updated schema to the model.

Validation rejects unknown fields at every level and bounds encoded specs and
outcomes to 4,096 bytes (the pinned re:agent observation cap), spoken text to
2,048 UTF-8 bytes, labels to 256 bytes, text to 1,024 bytes, group nesting to
three, total components to 32, answer fields to 12, and options per choice to
2–8. Identifiers are lowercase ASCII letters followed by lowercase letters,
digits, `_` or `-`, at most 32 characters. Field IDs and option values must be
unique. Controls other than newline/tab are rejected. The browser independently
validates network data and falls back to plain text for unknown/corrupt specs.

Every spec requires nonblank plain-text `spoken`. Covalent appends canonical
field labels, options, and speech instructions to the fallback, so a missing
option in the model's prose cannot hide that option from a voice-only user.
The spoken fallback numbers options and presents fields in traversal order;
users need not pronounce field IDs. Deterministic matching handles exact option
labels/values, ordinal references such as “the second one” or “the last one,”
comma-separated multi-choice selections (or `none`), and complete ordered field
answers. Comma-separated ordered fields are a fast path only when every field
is a single-choice/buttons field; forms with free text or multi-choice use
explicit semicolon-separated answers or model interpretation to avoid treating
“staging, I guess” as two independent field answers. Existing
`field_id: answer; field_id: answer` syntax remains optional, not required.
Multi-choice reserves `none` for an empty selection. A new answer matching one
choice or field's ID and a different one's label is ambiguous and is not guessed.
An exact visible choice label takes priority over an ordinal position, unless it
also matches a different option's value. A hidden value alone that conflicts with
a different ordinal position is ambiguous. Use an unambiguous position or the
form controls instead. For a spoken answer with this known
ambiguity, Covalent asks for clarification rather than letting the interpreter
choose. Historical receipts retain their original meaning. The plain-text fallback
is also what existing browser/native voice paths read aloud.

For a spoken form with free text, a short name-like single-field token, an
explicit complete multi-field `field: answer; field: answer`, or semicolon-ordered
fields with short, nonconversational text values can take the deterministic path. Other free-text utterances use interpretation even if the
old text parser could fill the field: a request to repeat or skip a question is
not automatically a value. This adds a model call and wait for those answers;
if it fails, the raw words are retained and a clarification remains available.
Typed and clicked answers and historical receipts retain their prior semantics.

When a nonempty, unattached spoken transcript requires interpretation, it stays
bound to the captured pending widget. A separate, throwaway **tool-free re:agent
Session**, using the chat's model/effort, receives the raw transcript, recorded
spoken fallback, complete field/option definitions, and bounded prior
clarification transcripts. It has no host tools, file/command tools, agents,
web search, or image generation. Its only accepted output is strict JSON:
`{"type":"answer","values":{...}}` or
`{"type":"clarify","question":"plain text"}`. Answers pass the identical
allowlist/type/completeness/size validator used by clicks, including canonical
option ordering. The interpreter is instructed to clarify ambiguous intent
rather than invent missing choices. Invalid, partial, refused, malformed, or
failed interpretations never claim an answer; Covalent asks for clarification
instead. Validation proves shape and allowed values, not semantic infallibility
of a model's interpretation.
Natural qualifiers such as “staging, I guess” are interpreted by the model, not
silently stripped by a fuzzy deterministic parser.

A clarification is a completed, readable/speakable conversation reply with a
fresh pending copy of the same fields/options. The old widget becomes stale,
not resolved. Prior transcripts carry forward so a later response can fill in
missing fields without repeating everything. The replacement, raw transcript,
and replay receipt are saved atomically; duplicate requests return the same
pair rather than interpreting/submitting twice. The original fallback wording
and legacy receipt validation remain supported for widgets saved before this
voice update.

Each transcript is bounded to 8,192 UTF-8 bytes. Clarification context holds at
most eight transcripts totaling 16,384 bytes; at the limit, a fixed question asks
the user to restate all choices rather than silently guessing from truncated
context. Clarifying questions are at most 1,024 UTF-8 bytes. Interpretation can
add a model request and latency/cost only when the deterministic fast path fails;
no paid-provider or live speech inference is used by the offline tests.

Both taps and recognized speech normalize to the same JSON field object, for
example `{"environment":"staging"}`. Multi-choice values are arrays in the
spec's option order. Unknown fields/options, duplicates, missing fields, and
invalid text fail validation. Text answers are at most 2,048 UTF-8 bytes each;
the complete encoded answer is at most 16,384 bytes. The next model turn includes the question,
widget/message IDs, and structured answer as explicitly labeled conversation
data, not a tool approval. Source metadata distinguishes button/text/voice
without changing the answer shape.

## Answer presentation and history

Widget-answer turns retain their original text, complete structured answer, and
model-facing context. The existing durable `confirmation_response` metadata is
also the explicit **widget-answer marker**; it is created during admission and
reconstructed from the stored receipt on reload. No new answer wire shape,
storage migration, role, prompt format, or model-history rewrite is introduced.

The shared browser/WKWebView thread suppresses the user row (including its Copy
action) only when a valid, unique, same-chat resolved widget receipt identifies
that user/request ID and any supplied marker agrees with its widget, source,
and values. The answer remains in the message array used for pairing replies,
reconciliation, retry protection, and model history. Older stored answers without
a marker can use the same durable receipt link. Plain JSON-looking user messages
and clarification transcripts are not classified by their text and remain
visible. Orphaned, pending, malformed, mismatched, or conflicting metadata fails
visible instead of displaying an unanswered form beside an invisible answer.

Frozen generic controls use recorded receipt values, not transient local form
state. A readable field-by-field summary shows option labels, explicit `None`
for empty multi-choice, and full entered text (including line breaks). Voice
receipts label this summary **Understood from voice**. Values remain escaped
plain text, never HTML/Markdown, and wrap on narrow screens. Selected buttons
remain visibly marked; Yes/No widgets also retain their stored selection.
Uncertain receipts show **Answer awaiting confirmation**, not a false successful
submission; rejected/stale attempts show **Attempted answers**. Reloading,
scrolling, or reopening the chat reconstructs presentation from stored history.

## Lifecycle and safety

Reuse the existing confirmation response endpoint, durable single-active-question
receipt, revision merging, idempotent request IDs, admission serialization,
archive/supersede behavior, and uncertain-send recovery. Existing Yes/No wire
values and stored rows remain compatible. An agent-authored widget is published
only after a validated, complete, run-scoped host call/result pair on a completed,
non-refused Run, with no subsequent tool call. If the model asks more than one
question, the last such call is used. The canonical fallback is retained even
when the final prose differs; substantive closing words remain visible as well.
Host-generated clarifications copy a previously validated question's
fields/options and separately validate the replacement question, without
fabricating a tool approval or resolving the original widget. Previews, refusals,
truncated observations, and forged or mismatched results are never actionable.

This extends the earlier Yes/No-only scope in
[covalent-confirmation-widget-design.md](covalent-confirmation-widget-design.md);
it does not change workspace-approval endpoints or grant tool authority.

## Verification

After the natural-voice update, `cargo fmt --check`, `cargo check`, and all
198 Rust tests passed (serial test execution); web typecheck, all 70 unit tests,
production build, and all 179 enabled Chromium browser checks passed (one
existing skip).
Browser checks cover desktop and phone emulation, ordinary Yes/No behavior,
all form controls, voice/text binding, stale/replayed receipts, inert hostile
text, malformed specs, and reconnect/retry behavior. No paid-provider, physical
phone, Safari, native Swift, or actual microphone/TTS device test was run.

During development, checks exposed and corrected host-schema decoder
compatibility, raw/canonical button-answer mismatches, and ambiguous spoken
aliases. An initial full Rust run also had fixture executable replacement
failures from concurrent builds; the final isolated serial run passed.

Natural-voice regressions cover ordinals, ordered fields, model interpretation
of raw hedged transcripts, strict invalid/partial-result clarification, multiple
clarification turns, idempotent replies, stale/cross-chat/null targets,
archive/busy/unresolved states, legacy near-limit fallback receipts, comma-list
receipt semantics, and history overflow when a restatement cannot fit. Browser
voice tests exercise real App/VoiceLoop routing with mocked VAD, transcription,
and audio; they do not test actual speech recognition or speaker output.

Development checks caught and corrected two receipt/history edge cases and
some fixture expectations/types. The first expanded full-browser run exceeded
the command's 120-second limit near completion; after confirming no test/server
process remained, it passed with a longer command timeout. A supplementary
strict TypeScript check of the widget browser tests exposed four preexisting
fixture type assertions; these were corrected without changing runtime code.


After the receipt-backed presentation follow-up, formatting/checking and all
**202 Rust tests**, **75 frontend unit tests**, production build, strict
TypeScript checks (including modified browser tests), and **199 Chromium browser
checks** passed, with one existing skip. New regressions verify hidden answer
rows/Copy actions, click/text/voice summaries, complete escaped multiline text,
empty selections, scroll/reload/reopen, legacy markers, fail-visible malformed
metadata, native-bridge rendering, ordered SSE receipt publication, durable
store reopening, and exact unchanged model-facing user bytes.

Development checks caught a checkpoint-free scripted test trying to reopen a
model Session, an unused test import, and a duplicate End voice mode interaction
in a targeted browser run that timed out. The tests were corrected; after
checking that no Playwright/Vite/test-server process remained, the final full
suite above passed. Reopened-store tests compare durable messages/receipts and
replay/no-admission evidence; exact model bytes are checked on the original
live scripted Session, not claimed from a nonexistent checkpoint. No new live
iOS/WebKit, device, microphone/TTS, or paid-provider verification is claimed.
