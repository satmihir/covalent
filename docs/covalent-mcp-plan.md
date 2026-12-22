# LAN MCP tools in Covalent chat threads

Status: milestones 1–3 implemented. End-to-end release verification and live LAN checks are pending. No MCP access by default. This plan covers regular chat threads, not delegated coding sessions, title generation, or attached native sessions.

## What the user sees

The operator selects named servers for all regular chats. Before sending a message, the user can see which servers are enabled and that discovery shares untrusted tool metadata with the model provider. A chat can discover tools without invoking them. The MCP panel and a dismissible first-use notice disclose that reads registered in the selected server's `read_only_tools` can run without review, including camera captures. Results can reach the provider, including privately cached image previews in this or later turns. Other invocations pause the reply for a human decision in the review card, not a separate question in chat. Deny is the default. Allow once covers exactly the displayed call. An identical second call needs another decision.

Only the Covalent host needs a network route to the LAN server. The browser and iPhone talk to Covalent, not to MCP. The embedded re:agent library owns discovery, TLS, credentials, argument validation, dispatch and crash recovery. Do not add a second client, proxy MCP through a generic host tool, or start a CLI per turn.

## Operator setup

Set `COVALENT_MCP_SERVERS=home,notes`. Unset or blank means disabled. Covalent trims aliases and rejects malformed, empty or duplicate elements before exposing the selection to the UI. re:agent validates the endpoint configuration when the chat opens or resumes. Never accept URLs or additional aliases from a chat, model, browser or workspace. Restart Covalent to change the selection. This includes existing threads on their next opening; disabling access does not erase prior history.

Configure the OS account running Covalent, not the phone or necessarily the account running the installer. Use `~/Library/Application Support/reagent/mcp.json` on macOS or `$XDG_CONFIG_HOME/reagent/mcp.json` (default `~/.config/reagent/mcp.json`) on Linux. Example for `COVALENT_MCP_SERVERS=home`:

```json
{
  "servers": {
    "home": {
      "url": "https://mcp.home.arpa:8443/mcp",
      "ca_file": "/etc/covalent/home-ca.pem",
      "bearer_env": "HOME_MCP_TOKEN"
    }
  }
}
```

Use MCP 2025-11-25 Streamable HTTP. LAN hosts require verified HTTPS, including private IPs. The certificate must match the configured name or IP. For an HTTP-only service, terminate TLS at the service or a trusted gateway; do not bypass verification. Omit `ca_file` to use system trust; an absolute CA file replaces that trust for this endpoint. Omit `bearer_env` for anonymous access. Otherwise supply the token in the service environment, never in the URL or chat. Keep credentials and CA files outside chat workspaces. Prefer narrowly scoped credentials. No OAuth or legacy SSE transport in v1.

Before enabling, use a compatible `reagent mcp list` then `reagent mcp inspect home` under the same account and environment. The first validates local configuration; the second connects and lists tools without invoking them. A separate CLI is not a runtime dependency. An invalid selection must produce an actionable, sanitized open/resume error, not silently broaden access. An unreachable server must not block startup with a network probe. Removing the setting and restarting restores ordinary chat.

## Session ownership and data flow

1. `src/main.rs` reads the operator setting into `Launch`. `src/chats.rs` subtracts the chat's saved disabled aliases before setting `SessionOptions.mcp_servers`. Enable `mcp_image_results` for selected servers on creation and use `resume_session_with_mcp_options` with the same selection and image policy in `Chats::session`. Keep saved host-tool schema checks and `Chats::attach` intact. Don't modify `title_options`, delegate options or historical checkpoints. Scripted tests stay MCP-free.
2. For each selected live chat, call `register_mcp_consent()` once before admitting messages. Store the returned `McpConsentApi` alongside its `SessionApi` in the live map. Never serialize either. Fail opening if registration fails; drop the guard on retirement, archive or replacement. A new opening requires a new guard. Do not hold chat, store or live-map locks while waiting for a human, Run or network request.
3. `Chats::follow` already reads Session events alongside the preview reader. Observe consent changes even on pages with no new Entries. Publish a status-only SSE hint and reconcile against the live guard on initial load, reconnect, event gaps and terminal transitions. A bounded refresh while a reply is pending covers missed hints, including a failed event reader. Don't wait for preview text or `wait_run` to learn that approval is needed.
4. re:agent exposes `mcp_list`, `mcp_describe` and `mcp_call`. The model must describe the tool and use a current revision. re:agent rejects mixed batches, revalidates the immutable review at claim, and dispatches at most once. Covalent never constructs `tools/call` or resubmits the message to continue a paused Run.

## HTTP and event contract

Covalent has one shared login, not per-device identities. **Any signed-in device can decide for a thread.** The backend is the sole re:agent owner. Closing a tab does not withdraw a request for other devices. If nobody answers, the library expires it after 120 seconds. Use HTTPS for remote access to Covalent as well as for the MCP connection.

The routes use the existing host and token checks in `src/http.rs`. Decision bodies must be JSON, at most 4 KiB, with no unknown fields. Browser writes must be same-origin: HTTP for direct loopback access, HTTPS for allowlisted proxy hosts. The proxy must preserve the public `Host`, including any nondefault port; forwarded headers do not set the origin. All consent responses use `Cache-Control: no-store`. Resolve only against the named chat's current live guard. Never reopen a checkpoint just to answer a stale prompt.

| Surface | Contract |
| --- | --- |
| Chat bootstrap | `GET /api/chats` includes `mcp_servers`, the operator-selected aliases. Show them in the MCP panel with a data-sharing disclosure. `POST /api/chats` accepts an optional `mcp_disabled` list, defaulting to empty. Chat snapshots include this list. Keep endpoint details for the consent review; no credentials. |
| SSE `mcp_consent` | `{chat_id, pending}` only. A hint to refetch, never authority to display or decide. |
| `GET /api/chats/{id}/mcp-consent/status` | `{enabled, pending}` only. Lets native voice stop during review even while the WebView is suspended. |
| `POST /api/chats/{id}/mcp-servers` | Accept `{server, enabled}` for one operator-selected alias on an idle, unarchived chat. Close the old opening before saving, return `{chat}` and broadcast `mcp_servers` with `chat_id` and `mcp_disabled`. |
| `GET /api/chats/{id}/mcp-consent` | Return `{pending: null}` or `{pending: {approval, call_id, server, endpoint, auth_mode, tool, revision, arguments_json}}` from `get_pending_mcp_call()`. `approval` is the complete library `McpApprovalRef`, including Run/opening identity and deadline. Serialize the validated arguments object to a JSON **string in Rust** so a JavaScript round trip cannot round large integers. |
| `POST /api/chats/{id}/mcp-consent` | Accept only `{request_id, approval, decision}`. `decision` is `allow_once` or `deny`. Echo the exact reference from GET. Call `resolve_mcp_call` and return `{receipt}`, not a claim of execution. Never accept replacement tool details or arguments. |

Use existing authentication and missing-chat errors, 400 for malformed decisions, 409 for stale, expired, conflicting or unavailable approvals, and 429 when the opening's receipt limit is reached. Verify chat binding before resolution. Let the guard handle duplicate receipts even after pending state clears; never resolve against whatever happens to be pending now. On a lost POST response, retry only the same decision with the same request ID and reference, never the tool. On conflict, refetch. If two devices disagree, the first accepted decision wins. Refresh both devices after a decision or withdrawal.

## Review and completion

- `web/src/api.ts`, `App.tsx` and `Thread.tsx`: show a dedicated review card on the active reply. Render the exact alias, endpoint, authentication mode, tool and complete arguments as inert text. Escape controls and bidirectional formatting characters. Preserve JSON escapes and numeric spellings. Allow scrolling, not truncation. If full review is unavailable, disable approval. Do not render server content as Markdown, HTML, links or widget instructions.
- Provide explicit **Deny** and **Allow once** buttons, default focus to Deny, and show remaining time from the display deadline. The server clock enforces expiry. Disable both buttons during submission. Discard stale fetches on thread changes; clear the card on terminal state, cancellation, expiry or replacement. Never carry a decision to the next request.
- Keep `ConfirmationPanel` and ordinary message handling separate. Conversation confirmations are data, not permissions. Typing, pressing Enter in the composer, pasting, model-generated widgets and saying “yes” must never approve. Stop voice auto-send and speech playback during review without cancelling the Run; the user can restart voice afterward. Do not read arguments aloud. While voice is active, native iOS also checks the status-only endpoint. A locked phone can time out safely. Verify in the iPhone `WKWebView` as well as a desktop browser.
- `src/activity.rs` and `Chats` completion handling: show concise tool status, not arguments. A server-reported `mcp_tool_error` may have changed external state. For `effect_unknown`, recovered uncertainty or cancellation with an unknown MCP effect, preserve a visible warning: “The server may have acted. Check it before trying again.” Inspect effects even when the Run says `cancelled`. Never auto-retry or replay. Preserve the warning across reload and interrupted-reply recovery. Before allowing a call, store a bit marking that Run as possibly dispatched. Clear it on settled completion; after an interrupted reply it can only produce a warning, never restore approval or cause a retry.
- Keep review payloads out of SSE, Covalent message rows, request logs, analytics and browser storage. Normal re:agent history, traces and checkpoints may contain model arguments and bounded results. Update the README privacy statement: approved arguments can leave the host for the selected server; discovery metadata and results can reach the provider. Treat remote content as untrusted.

## Implementation milestones

Each milestone should be independently reviewable. Keep the setting off in deployments until the approval UI works. Run the relevant checks, report results and stop before starting the next milestone.

### 1. Dependency and discovery

Follow [the pin update guide](../.agents/skills/bump-reagent/SKILL.md). Confirm re:agent [PR #340](https://github.com/satmihir/re-agent/pull/340) is included in upstream `main` before updating `Cargo.toml` and `Cargo.lock`; review intervening changes. Do not pin the feature branch. Wire launch, creation, resume and disclosure. With no guard yet, `mcp_call` may be advertised but must fail closed.

Test disabled and invalid configuration, selected vs unselected aliases, new and resumed threads, restart with selection removed, unchanged title/delegate behavior and zero invocation without an owner. Use temporary config roots and loopback provider/MCP listeners, not the scripted provider for MCP tests.

### 2. Consent backend

Implement live guard ownership, routes and SSE reconciliation. Test authentication, wrong chat/opening, tampered references, extra payload fields, stale revisions, denial, expiry, cancellation, duplicate receipts and competing devices. Assert zero calls on rejection and exactly one matching request on approval. Cover a second identical call and a pending review with no preview text. Verify status events contain no review data.

### 3. Thread and voice experience

Implement the card, activity and uncertainty states. Update setup and privacy docs. Test control characters, large integers, long reviews, keyboard and voice isolation, background tabs, switching threads, reconnect and expiry. Verify the next reply continues on the same Run. Check that cancellation after dispatch cannot appear as a harmless denial.

### 4. End-to-end verification and release

Run `cargo fmt --check` and `cargo test --locked` at the repository root; in `web/` run `npm run typecheck`, `npm test` and `npm run test:browser`. Exercise a real browser against local fixtures: discover, deny, allow once, repeat, lose a reply after a recorded mutation, then restart. Assert no duplicate mutation or automatic replay and a durable uncertainty warning. Keep automated checks independent of LAN access and real credentials.

Separately, with the operator's permission, inspect the intended LAN endpoint from the Covalent host. Verify an untrusted CA or wrong hostname fails, then use valid trust and a harmless tool. Deny first, approve once, confirm one server request and repeat from the phone after reconnecting. Record server version, auth mode, platform and results without secrets. Offline fixtures alone do not establish LAN interoperability.
