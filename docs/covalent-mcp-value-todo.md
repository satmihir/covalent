# MCP value: TODO

Findings: [covalent-mcp-value-analysis.md](covalent-mcp-value-analysis.md).
Check items off as they land. `<- ACTIVE` marks the current one. Leak numbers
refer to "Where value leaks today" in the findings.

## Done

- [x] Pull latest Covalent, read re:agent MCP client and Covalent wiring
- [x] Write up design, build and value leaks
- [x] Owner picked direction: prompt and step tax together, re:agent in scope
- [x] Covalent prompt: MCP section when servers are selected (leak 1).
      New chats only: a Session's instructions are fixed when it opens
- [x] re:agent: operator `description` per server in `mcp.json`, declared
      beside the alias in `mcp_list`, so reopened chats see it too (leak 1)
- [x] re:agent: stable revisions. Bound to the opening and to the shown
      description and schema, survive catalog refresh, a call refreshes an
      aging catalog instead of failing stale (leak 2)
- [x] Merged: [re-agent#343](https://github.com/satmihir/re-agent/pull/343)
      and [covalent#33](https://github.com/satmihir/covalent/pull/33)
- [x] Merged: [covalent#34](https://github.com/satmihir/covalent/pull/34),
      Covalent builds on re:agent `2deb332`, README documents `description`

## Covalent

- [ ] Owner: deploy `main` at `8bdbacb` (skill: `deploy`). Until then the
      running server has none of this
- [ ] Activity rows show alias and tool name, never arguments (leak 5)
- [ ] Voice path through review: native approve sheet, or a spoken
      "needs your approval on screen" before going quiet (leak 4)
- [ ] MCP panel shows each server's operator note (needs a re:agent API)
- [ ] Milestone 4 of the MCP plan: live LAN verification (leak 9)

## Google account connect

Design: [covalent-mcp-google-connect.md](covalent-mcp-google-connect.md).
Google hosts the MCP servers; the missing piece is a fresh token per request.

- [x] Research: Google's endpoints, tools, scopes and sign-in, probed live;
      what re:agent refuses or cuts; three routes compared
- [x] Owner picked the route: Covalent signs in, re:agent takes the token
      from its host
- [x] re:agent, built on branch `claude/host-mcp-servers`: host-defined MCP
      servers with a token function, a tool allowlist and preapproved reads;
      401 reported apart from 403
- [ ] Owner: review and merge
      [re-agent#350](https://github.com/satmihir/re-agent/pull/350), then bump
      the pin  `<- ACTIVE`
- [ ] Owner: decide the Gmail read policy (recommended: reads preapproved,
      Gmail off in new chats)
- [ ] Owner spike, no code: Cloud project, OAuth client, a one-hour
      `gmail.readonly` token in `bearer_env`, try it for an hour. Confirms
      the account is eligible and shows real result sizes
- [ ] Owner: read Google's agent terms (30-day cap on derived data) against
      Covalent keeping chat history
- [ ] Covalent backend: Google client settings, connect, callback, status,
      disconnect and revoke, token store and refresh, built-in server list
- [ ] Covalent UI: Connections screen, reconnect state, Google servers
      grouped in the MCP panel, per-chat toggles as today
- [ ] iOS: open Google sign-in outside the web view
- [ ] Bigger reads: lift or page the 32 KiB result cap for text (leak 6)
- [ ] Writes: drafts and calendar events through the review card
- [ ] Later: any OAuth MCP server (metadata discovery, CIMD, registration)

## re:agent

- [ ] Low priority, unrelated: one `agents::context` test fails in the cloud
      container on untouched `main` (`2959a58`) but passes in CI on Linux and
      macOS, so it depends on the environment:
      `sharing_admission_matches_prepublication_bytes_at_each_window_boundary`
- [ ] Revisions across openings: today a restart, model switch or per-chat
      toggle still costs one describe per tool. Decide whether to drop the
      opening binding
- [ ] Batches made only of registered reads (leak 3, design first)
- [ ] Collapse list and describe for small catalogs (leak 2, design first)
- [ ] Scoped sticky approval: this tool, this chat (leak 4, design first)
- [ ] More result kinds: several images, resource text (leak 6)
- [ ] Keep-alive per server (leak 8)
- [ ] stdio or OAuth transport, only if a wanted server needs it (leak 7)

## Owner, no code

- [ ] Inventory the live `mcp.json`: servers, tools, registered reads
- [ ] Register every genuinely safe read in `read_only_tools`
- [ ] Rename aliases for what they do
- [ ] Write a `description` per server (available once deployed)
- [ ] Shape owned servers for this client: coarse tools, strong first 512
      bytes of description, compact text, one image per result
- [ ] Decide: is voice the main MCP surface, or the chat thread?
