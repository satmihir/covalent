# MCP in Covalent and re:agent: how it works and where value leaks

Status: analysis of Covalent `ff2909d` and re:agent `e58f015` (the pinned
rev). Since then leaks 1 and 2 have fixes in flight, see "Changes made" at the
end. Everything above that section describes the pinned behaviour. Companion to
[covalent-mcp-plan.md](covalent-mcp-plan.md) and re:agent's
`docs/design/mcp-client.md`. Next steps live in
[covalent-mcp-value-todo.md](covalent-mcp-value-todo.md).

## One-paragraph model

re:agent is the MCP client and owns everything on the wire. Covalent only
picks aliases, owns the human consent guard, and renders the review card. The
model never sees remote tools as native tools. It gets three fixed tools
(`mcp_list`, `mcp_describe`, `mcp_call`) and walks them in order. Every call
is treated as a possible write unless the operator has registered that exact
tool name in `read_only_tools`.

## Layer map

| Layer | Where | Owns |
| --- | --- | --- |
| Config | `reagent/mcp.json` (re:agent `rust/src/mcp.rs`) | alias, `url`, `ca_file`, `bearer_env`, `read_only_tools` |
| Transport | `mcp/http.rs` | pinned dial, TLS, no redirects, proxies, cookies, retries or compression |
| Protocol | `mcp/protocol.rs` | MCP 2025-11-25 Streamable HTTP, `initialize`, `tools/list`, `tools/call`, JSON or SSE on the POST |
| Catalog and results | `mcp/discovery.rs` | catalog cache, cursors, revisions, redaction, result shaping, image previews |
| Tool surface | `tools.rs`, `run_loop.rs` | declarations, run-scope gating, solo-call rule, effect tracking |
| Consent | `session_api/mcp_consent.rs` | one owner per opening, pending request, receipts, claim |
| Host | Covalent `src/chats.rs`, `src/http.rs` | alias selection, per-chat disable, consent routes, SSE hints, unknown-effect bit |
| UI | `web/src/McpServers.tsx`, `McpReviewCard.tsx`, `mcpConsent.ts`, iOS `CovalentVoice` | panel, review card, voice stop |

## Call path

1. Operator sets `COVALENT_MCP_SERVERS=home,notes`. `main.rs` validates alias
   syntax only. No network, no config read.
2. Chat create or resume: `chats.rs` subtracts the chat's `mcp_disabled`, sets
   `SessionOptions.mcp_servers` and `mcp_image_results = true`.
   `Discovery::open` validates `mcp.json`, loads the CA and bearer token, still
   no network. Covalent registers the consent guard (`LiveChat::new`).
3. Model calls `mcp_list(server)`. First use does `initialize`,
   `notifications/initialized`, then every `tools/list` page. The catalog is
   cached for 5 minutes. Output is paged at 25 tools with descriptions clipped
   to 512 bytes.
4. Model calls `mcp_describe(server, tool)`. Returns the full description, the
   input schema, a fresh UUID `revision`, and `preapproved_read_only: true` if
   registered.
5. Model calls `mcp_call(server, tool, revision, arguments_json)`. It must be
   the only tool call in that response.
   - Registered read: the consent claim is immediate, no card.
   - Anything else: re:agent publishes a pending request. Covalent sends an SSE
     hint, the browser fetches the review, the human picks Deny or Allow once
     within 120 seconds. Any signed-in device can decide.
6. re:agent rechecks the revision, sends one `tools/call` (60 s cap), then
   shapes the result: text blocks and `structuredContent` within 32 KiB, the
   first image as a cached preview, everything else listed under `omitted`.
7. Covalent shows a generic activity row. If the effect is unknown it stores a
   durable warning and hides Retry.

## Design choices that shape value

These are deliberate. Each is a safety win and a capability cost.

- **Indirect tool surface.** Remote tools cannot shadow built-ins, big catalogs
  cost no context, no per-provider schema translation. Cost: extra model steps
  and the model has no idea what a server offers until it looks.
- **Untrusted metadata.** Server `instructions`, tool `title`, `annotations`
  (including `readOnlyHint`) and `outputSchema` are dropped. Only name,
  description and input schema reach the model, and only through tool results.
- **Opening-bound revisions.** A revision is a random UUID tied to the catalog
  generation. It dies with the 5 minute TTL, a session 404, a
  `list_changed` notification, a model switch, a per-chat toggle or a restart.
- **One call per response.** `run_loop.rs` rejects any batch that includes
  `mcp_call`. No parallel reads.
- **No sticky approval.** Allow once covers one exact call. The only bypass is
  operator registration in `read_only_tools`, which the client takes on trust.
  It does not verify that the tool is actually read only.
- **Narrow transport.** Streamable HTTP only. HTTPS required except literal
  loopback. Bearer token or anonymous. No stdio, OAuth, legacy SSE, resources,
  prompts, sampling or elicitation.
- **Regular chats only.** Coding sessions, title generation, attached native
  sessions, plan mode, read-only and child runs get nothing.

## Where value leaks today

Ordered by how much I think each one costs in practice.

1. **The model does not know what the servers are for.** `src/prompt.txt` and
   the appended coding, confirmation and widget prompts never mention MCP. The
   only signal is the alias list inside the `mcp_list` description. With
   aliases like `home` and `notes` the model has to guess that "is the garage
   open?" is an MCP question. Expect it to answer from general knowledge or
   reach for web search instead.
2. **Step tax.** First use in a chat is three model steps before any answer
   (list, describe, call). Because revisions expire after 5 minutes and chat
   turns are usually further apart than that, most later turns pay two or
   three more: the model tries the old revision, gets `mcp_stale`, describes
   again, calls again. Each step is a full model round trip. This is the main
   latency cost, and it hurts voice most.
3. **Serial reads.** Four camera snapshots are four model steps. The budget is
   30 steps and 40 tool calls per reply (`MAX_STEPS`, `MAX_TOOL_CALLS`).
4. **Review breaks voice.** A reviewed call stops speech and blocks spoken
   sends until someone taps the card. On a locked phone the request expires
   and the model sees `permission_denied`. Only registered reads work hands
   free.
5. **Opaque activity.** The thread says "Processing an MCP tool call" with no
   server or tool name. Hard to tell what happened or which server is slow.
6. **Result ceiling.** 32 KiB of text plus structured content. Structured
   content that does not fit is dropped whole. Only the first image survives,
   only JPEG, PNG or WebP up to 8 MiB. Audio, resources and resource links are
   omitted. Up to 8 previews stay live in a request.
7. **Reachable servers.** No stdio and no OAuth rules out most off-the-shelf
   and hosted servers without a gateway in front.
8. **Connection churn.** Every MCP request opens a new connection
   (`Connection: close`, new runtime per operation). Discovery is at least
   three handshakes. Small next to model latency, noted for completeness.
9. **Unverified in the wild.** Both plans list live LAN interoperability as
   pending. Fixtures are loopback only.

## Levers, by cost

### No code (operator and server side)

- Register every genuinely safe read in `read_only_tools`. This removes the
  card, keeps voice alive and is the single biggest latency and friction win.
- Name aliases for what they do. The alias is the only upfront hint. 32
  characters, `[a-z][a-z0-9_-]`.
- Shape servers you control for this client: coarse tools that do a whole job
  in one call, a strong first 512 bytes of description, compact text results,
  one image per result, schemas well under 32 KiB, replies well under 60 s.
- Use Personalization as a stopgap to tell the model what each server covers.

### Covalent only

- Add an MCP section to the system prompt when servers are enabled (same
  pattern as `IMAGES`): the list, describe, call flow, how to recover from
  `mcp_stale`, that preapproved reads proceed without asking, and that
  reviewed calls must not be double confirmed in chat.
- Add operator-authored per-server blurbs (trusted, unlike server
  `instructions`) and inject them into that section. This fixes leak 1.
- Show alias and tool name in activity rows. Arguments stay out.
- Give voice a way through review: a native approve sheet or at least a spoken
  "needs your approval on screen" before going quiet.
- Finish milestone 4 against a real LAN server.

### re:agent (upstream, changes the safety contract, needs design)

- Stable revisions: derive from a hash of name, description and schema, or
  refresh on stale and accept when unchanged. Removes most of the per-turn
  step tax.
- Collapse list and describe for small catalogs, or let `mcp_list` return
  schemas and revisions when they fit.
- Allow batches made only of registered reads.
- Scoped sticky approval (this tool, this chat) for low-risk writes.
- Keep-alive per server.
- More result kinds: multiple images, resource text.
- stdio or OAuth transports if the target servers need them.

## Open questions for the owner

- Which servers and tools are actually configured today, and which of those
  are registered reads?
- Is voice the main surface for MCP, or the chat thread?
- Is changing re:agent on the table, or should this round stay in Covalent?

## Changes made

Covalent, merged in covalent#33:

- `src/chats.rs` adds an MCP section to the instructions of new chats when
  the operator has selected servers. It names no server, because a chat's
  instructions are fixed at open and servers can be toggled later.

re:agent, merged as `2deb332`:

- **Operator description.** Optional `description` per server in `mcp.json`,
  one line, at most 200 bytes. Declared beside the alias in `mcp_list`, so it
  reaches every opening including old chats. Server-supplied text still never
  enters declarations.
- **Stable revisions.** A revision is now a hash of a per-opening key plus the
  exact description and schema shown to the model. `mcp_call` refreshes a
  catalog that is missing or within 150 seconds of expiry, then checks the
  revision. Unchanged tool: the call proceeds. Changed tool: `mcp_stale`
  before review or send. No description yet in this opening: `mcp_stale`
  with no connection. Reset and workspace switch still retire every revision.
  Net effect: later turns cost one model step per call instead of two or three.

What did not change: consent, the solo-call rule, the transport, result
limits, and the rule that a new opening needs a new description.

Covalent then moves its pin to `2deb332`, which is what makes the two re:agent
changes take effect in chats. Until that is merged and deployed, the running
server still has five-minute revisions and no server descriptions.
