# Connecting a Google account to Covalent over MCP

Status: re:agent half merged (re-agent#350). Covalent half built, read only, on
branch `claude/gallant-thompson-aimlzb`. It waits on `reactor` moving to the same
re:agent commit. No real Google account has signed in yet.
Written 2026-12-23. Checklist:
[covalent-mcp-value-todo.md](covalent-mcp-value-todo.md). Background:
[covalent-mcp-value-analysis.md](covalent-mcp-value-analysis.md).

## Short answer

Closer than expected. Google hosts its own Workspace MCP servers, so there is
no Gmail server to write or run. re:agent can already reach them: it allows
any public HTTPS endpoint and sends a bearer token. The one missing piece is
the token. Google's access tokens last an hour, and re:agent only reads a
fixed token from an environment variable. So the work is: Covalent signs in to
Google, keeps a refresh token, and hands re:agent a fresh access token for each
request. Turning a server off for one chat already works (the MCP panel).

## What Google offers

Checked by calling the endpoints without credentials on 2026-12-23.

| Server | Endpoint | Tools | Read tools |
| --- | --- | --- | --- |
| Gmail | `https://gmailmcp.googleapis.com/mcp/v1` | 30 | 7: `search_threads`, `get_thread`, `get_message`, `list_labels`, `list_drafts`, `get_draft`, `list_filters` |
| Calendar | `https://calendarmcp.googleapis.com/mcp/v1` | 9 | 5: `list_events`, `get_event`, `search_events`, `list_calendars`, `suggest_time` |
| Drive | `https://drivemcp.googleapis.com/mcp/v1` | 18 | 9, including `search_files`, `read_file_content` |
| Docs | `https://docsmcp.googleapis.com/mcp/v1` | 2 | `read_doc` |
| Sheets | `https://sheetsmcp.googleapis.com/mcp/v1` | 9 | `get_values`, `get_spreadsheet` |
| Slides | `https://slidesmcp.googleapis.com/mcp/v1` | 4 | 3 |
| Chat | `https://chatmcp.googleapis.com/mcp/v1` | 14 | 5 |
| Tasks | `https://tasksmcp.googleapis.com/mcp/v1` | 12 | 3 |
| Cross-product search | `https://workspacemcp.googleapis.com/mcp/v1` | 1 | `search_corpus` |

Keep and Meet endpoints answer but list no tools. "Read tools" counts the
ones the server marks `readOnlyHint`. Treat that as a starting list: Covalent
should ship its own list and not trust the server's hints.

- Protocol `2025-11-25`, Streamable HTTP, stateless, no `listChanged`. This is
  what re:agent already speaks.
- `initialize` and `tools/list` answer without credentials. `tools/call`
  answers HTTP 401 with a `WWW-Authenticate` header that points at metadata.
- The authorization server is `https://accounts.google.com`. Its metadata has
  no registration endpoint and no Client ID Metadata Document support, so the
  client must be registered by hand in a Google Cloud project. PKCE `S256` is
  supported. The token endpoint wants a client secret.
- Scopes are published per tool. Example: `search_threads` accepts
  `gmail.readonly`; `send_message` does not. A token that holds only read
  scopes cannot write, whatever the model asks for. That is read-only enforced
  by Google, which is stronger than Covalent's `read_only_tools` list.
- Gmail has a second endpoint, `/mcp/v1self`, with 25 tools. It lacks
  `send_message`, `reply` and `forward`.

From press and blog posts, not checked against Google's own pages (the docs
site is blocked from the cloud session that wrote this):

- General availability on 2026-11-24. A free tier of about 5,000 requests a
  day per product per project. Paid tiers bill from 2027-04-01.
- From 2027-02-01 Google requires outside AI agents to use these servers or
  its CLI in place of the REST APIs. So this is the route with a future.
- Setup needs a Cloud project with each product's MCP API enabled, and an
  OAuth client created with "Use this client for an AI-powered agent" ticked.
- Sending mail on `/mcp/v1` needs form elicitation, which re:agent does not
  offer. Drafts do not.
- The terms cap how long an agent may keep data derived from Workspace at 30
  days. Covalent keeps chat history, tool results included, until deleted.
  Whether that term reaches a single person's own use is for the owner to read.

## What re:agent and Covalent have today

- Any HTTPS endpoint is allowed; plain HTTP only to literal loopback.
- One credential kind: a bearer token read from the environment variable
  named by `bearer_env` when a request is built. No refresh, no OAuth.
- HTTP 401 and 403 both become `mcp_auth`, "check the configured credential".
  Covalent cannot tell "sign in again" from "this token may not do that".
- Servers come only from `mcp.json`, chosen by `COVALENT_MCP_SERVERS`.
- Per-chat on and off exists: the MCP panel, stored as `mcp_disabled`.
- Covalent answers on `localhost` and on the names in `COVALENT_HOSTS`, for
  example a Tailscale HTTPS name. Google accepts both as redirect addresses.
  It does not accept a bare LAN IP.

## Where Google's servers hit re:agent's limits

Found from the live tool lists. None blocks read-only Gmail and Calendar.

1. Tool results are capped at 32 KiB. A long thread, a document or a Drive
   file will be cut. This is the largest gap for Docs and Drive.
2. `mcp_describe` refuses anything over 32 KiB. `update_doc` (35 KB of
   description), `update_presentation` and `update_spreadsheet` cannot be
   described, so they cannot be called. Read tools are unaffected.
3. The catalog still lists every tool. With a read-only token the model sees
   30 Gmail tools and 23 of them fail. A per-server tool allowlist fixes
   that and shortens `mcp_list` to one page.
4. No elicitation, so no send, reply or forward. Drafts would work.
5. A new TLS connection per request. Slower against Google than on a LAN.

## Three ways to get there

**A. Token-injecting proxy, no product change.** A small local process holds
the refresh token, listens on loopback, and forwards to Google with a fresh
access token. `mcp.json` points at `http://127.0.0.1:PORT/gmail`. About a
hundred lines, but no UI, setup by hand, and thrown away later.

**B. Covalent signs in, re:agent takes the token from its host. Recommended.**
Same split as consent: the host owns the person, re:agent owns the protocol.

- re:agent: let the embedding host define MCP servers in code, each with a
  URL, a description, an allowlist of tools, the preapproved reads, and a
  function that returns the current bearer token. The function is called when
  a request is built, so a token is never older than that. Report 401 apart
  from 403 so the host can say "reconnect".
- Covalent: OAuth sign-in, token storage, the list of Google servers, and the
  screens.

**C. OAuth inside re:agent.** The CLI would get it too, but re:agent would
need a browser flow and a token store of its own. Not worth it now.

## The re:agent half, as built

Merged as re-agent#350. Covalent uses it like this:

- `SessionOptions.mcp_host_servers` when a chat opens, and
  `resume_session_with_host_mcp` when it reopens. Both take `McpHostServer`:
  `alias`, `url`, `description`, `tools` (the only ones offered),
  `read_only_tools` (run without review) and `token`.
- `McpTokenSource::new(|rejected| ...)` returns the current access token. It
  runs before every discovery and every call, so Covalent must cache. It may
  block for up to 15 seconds. `rejected` is the token Google just refused with
  HTTP 401: drop that one from the cache and refresh. An `Err` is shown to the
  model and nothing is sent, so write it for the user: "Google sign-in
  expired. Reconnect it in Settings."
- A tool call answered with HTTP 401 has code `mcp_unauthorized` and no
  effect, and the reply continues. HTTP 403 is still `mcp_auth`, and still
  counts as an uncertain outcome when it answers a call, which stops the reply.
- A changed token does not cost the model a new description.

All nine Google servers were listed through re:agent's own client on
2026-12-23, without credentials. No signed-in call has been made.

## The Covalent half, as built

- `src/google.rs`: the list of services, sign-in, token refresh, revoke. Seven
  services: Gmail, Calendar, Drive, Docs, Sheets, Slides, Tasks. Each is its own
  server (`google-gmail` and so on) with one read scope and a fixed list of read
  tools. All of them were checked against Google's per-tool scope metadata: no
  write tool accepts any of the scopes.
- `GET /api/connections`, `POST` and `DELETE /api/connections/google`, and the
  callback. The callback takes no Covalent cookie, because the iPhone app signs
  in in Safari. A random, single-use, ten-minute `state` authorizes it.
- The iOS app needed no change: it already opens other sites in Safari.
- Policy choice 2 below: Gmail is off in new chats, and connecting it turns it
  off in every chat that already exists. Reconnecting keeps each chat's choice.
- An open chat gets a changed set of servers with its next message.
- `resource` is not sent to Google.

Left out on purpose: writes, Google Chat (as far as we know it needs a Workspace
account), cross-product search (it would reach Gmail with Gmail off),
`download_file_content` (encoded bytes) and slide thumbnails (a link the chat
cannot open).

Checked: a fake Google for every path, the real page in a browser, and Google's
live token endpoint with a made-up client. Not checked: a real sign-in, a real
signed-in tool call, the installed iPhone app.

## Design for B

What follows is the plan as first written. Where it differs, the section above
is what was built.

Owner setup, once: a Google Cloud project, the MCP APIs enabled, one OAuth
client of type "Web application" whose redirect address is
`https://<covalent host>/api/connections/google/callback`. Client ID and
secret go in `.env` beside the model keys. Covalent cannot ship a shared
client: Gmail scopes are restricted, and a shared client would need Google's
security review.

Connect flow:

1. Settings, Connections, "Connect Google". Pick products (Gmail, Calendar,
   Drive and so on) and a level for each: read only, or read and write.
2. Covalent redirects to Google with PKCE, a one-time `state`, offline
   access, and exactly the scopes picked. The page shows the redirect address
   to copy into the Cloud console if it is missing.
3. Google redirects back. Covalent checks `state`, trades the code for
   tokens, and stores the refresh token on the host, readable only by the
   service account. It never reaches the browser, the model or a log.
4. Each Google server now appears in the MCP panel like any other, with a
   built-in description. New chats get them; a chat can turn any off.

In use:

- Before each request Covalent returns an access token with at least a few
  minutes left, refreshing when needed.
- Read only means two things at once: the token holds only read scopes, and
  the tool allowlist holds only read tools.
- If refresh fails or Google answers 401, the server shows "Reconnect" in the
  panel and the chat says so plainly. Nothing is retried.
- Disconnect revokes the token at Google and deletes it locally.

Things that will bite:

- **The iOS app is a web view.** Google refuses sign-in inside embedded web
  views. Connect has to open in Safari or a system sign-in sheet. Connecting
  once from a desktop browser covers every device, since the token lives on
  the server.
- **Seven-day sign-outs.** While the Cloud project's consent screen is
  "External" and "Testing", refresh tokens reportedly die after seven days.
  Publishing it to "In production" unverified, or using an "Internal" client
  on a Workspace domain, avoids that.
- **Account type.** Whether a personal `@gmail.com` account may use these
  servers is not confirmed. The spike below answers it in minutes.
- **`resource` parameter.** The MCP spec says to send it; Google may reject
  unknown parameters. Test, and omit for Google if needed.

## The risk worth deciding on purpose

Email is text written by strangers. Covalent chats have web search on. A chat
that can read mail without asking, and can search the web, can be talked into
leaking mail by a message that says so: the model reads the message, then puts
private text into a search query. A read-only token does not stop this.

Choices, least to most friction:

1. Preapprove Google reads everywhere. Smoothest, exposed to the above.
2. Preapprove reads, but Gmail is off in new chats until turned on.
3. Gmail reads ask once per chat ("allow reading mail in this chat").
4. Every Gmail read asks. Safe, tedious.

Calendar, Tasks and the owner's own Drive files carry less of this risk than
mail, so the choice can differ by product. Recommended start: 2 for Gmail, 1
for Calendar and Tasks.

## Order of work

0. Spike, owner, no code. Make the Cloud project and client, get a one-hour
   `gmail.readonly` access token by hand, put it in an environment variable,
   add a `gmail` server to `mcp.json` with `bearer_env`, restart, and use it
   for an hour. Proves the account is eligible and shows real result sizes.
1. re:agent: host-defined servers with a token function and a tool
   allowlist; 401 reported apart from 403.
2. Covalent backend: client settings, connect, callback, status, disconnect,
   token store and refresh, the Google server list.
3. Covalent UI: Connections screen, reconnect state, Google servers grouped
   in the MCP panel. Sign-in opened outside the web view on iOS.
4. Bigger reads: lift or page the 32 KiB result cap for text.
5. Writes: drafts and calendar events through the existing review card.
6. Any OAuth MCP server, not only Google: discovery from the server's
   metadata, Client ID Metadata Documents, dynamic registration.

## Sources

Checked directly: the endpoints in the table, their
`/.well-known/oauth-protected-resource` metadata, and
`https://accounts.google.com/.well-known/oauth-authorization-server`.
MCP authorization spec, revision 2025-11-25, read from the spec repository.

Not checked against Google's own pages:

- [Google Workspace Updates, MCP servers and usage tiers](https://workspaceupdates.googleblog.com/2026/11/mcp-servers-cli-standardized-usage-tiers-now-available.html)
- [Configure the Google Workspace MCP servers](https://developers.google.com/workspace/guides/configure-mcp-servers)
- [Configure the Gmail MCP server](https://developers.google.com/workspace/gmail/api/guides/configure-mcp-server)
- [Android Authority on the agent rules and the 30-day limit](https://www.androidauthority.com/google-ai-agent-rules-gmail-drive-mcp-30-day-limit-3747088/)
- [TechRadar on the agent rules](https://www.techradar.com/pro/google-is-tightening-the-rules-on-third-party-ai-agents-connecting-to-gmail-and-drive-heres-what-you-need-to-know)
- [Tech Stackups on the Gmail server and sending](https://techstackups.com/articles/google-workspace-ai-agents-mcp/)
