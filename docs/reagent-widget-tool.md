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
host declarations admit only `re:agent`. Native Claude Code is launched through
`src/native_cli.rs`/`src/native_sessions.rs`, with no host-tool registration or
MCP bridge. Titles remain tool-free. New chats get the declaration; existing
Sessions retain their saved declarations on resume, as with `show_confirmation`.
Create a new chat to use this tool rather than rewriting old checkpoints.

**Detached coding Sessions are a separate boundary.** `Coding::launch`
(`src/coding.rs`) runs `covalent reagent serve` in another process;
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
(`id`, `label`, `options`), `text_input` (`id`, `label`), and `group`
(`label`, `components`). Options contain only `value` and `label`. All form
fields are required. Groups use one fixed presentation; the model cannot
specify CSS, colors, HTML, URLs, scripts, event handlers, arbitrary layout,
network requests, or tool actions. Text is rendered as escaped React text.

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
Single fields accept exact option labels/values, comma-separated multiple
choices (or `none`), or text. Multi-choice reserves the option value/label
`none` for an empty selection. Multiple fields use
`field_id: answer; field_id: answer` with every field supplied; unique labels
also work. Exact IDs/option values take precedence over labels, so labels with
punctuation or aliases cannot make a field unanswerable. Ambiguous or partial
answers are not guessed. The plain-text
fallback is also what existing browser/native voice paths read aloud.

Both taps and recognized speech normalize to the same JSON field object, for
example `{"environment":"staging"}`. Multi-choice values are arrays in the
spec's option order. Unknown fields/options, duplicates, missing fields, and
invalid text fail validation. Text answers are at most 2,048 UTF-8 bytes each;
the complete encoded answer is at most 16,384 bytes. The next model turn includes the question,
widget/message IDs, and structured answer as explicitly labeled conversation
data, not a tool approval. Source metadata distinguishes button/text/voice
without changing the answer shape.

## Lifecycle and safety

Reuse the existing confirmation response endpoint, durable single-active-question
receipt, revision merging, idempotent request IDs, admission serialization,
archive/supersede behavior, and uncertain-send recovery. Existing Yes/No wire
values and stored rows remain compatible. A widget is published only after one
validated, complete, run-scoped host call/result pair and an exact final fallback
match. Mixed successful question widgets fail closed. Previews, refusals,
truncated observations, and forged or mismatched results are never actionable.

This extends the earlier Yes/No-only scope in
[covalent-confirmation-widget-design.md](covalent-confirmation-widget-design.md);
it does not change workspace-approval endpoints or grant tool authority.

## Verification

After merging the updated default branch, `cargo fmt --check`, `cargo check`,
and all 160 Rust tests passed
(serial test execution); web typecheck, all 60 unit tests, production build,
and all 151 enabled Chromium browser checks passed (one existing skip).
Browser checks cover desktop and phone emulation, ordinary Yes/No behavior,
all form controls, voice/text binding, stale/replayed receipts, inert hostile
text, malformed specs, and reconnect/retry behavior. No paid-provider, physical
phone, Safari, native Swift, or actual microphone/TTS device test was run.

During development, checks exposed and corrected host-schema decoder
compatibility, raw/canonical button-answer mismatches, and ambiguous spoken
aliases. An initial full Rust run also had fixture executable replacement
failures from concurrent builds; the final isolated serial run passed.
