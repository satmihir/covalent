# Inline tool images

re:agent validates each original (PNG, JPEG, or WebP), saves a bounded,
metadata-free PNG in its immutable preview cache, and publishes ordered
`data.previews` descriptors in the accepted MCP tool outcome. Covalent and
the model adapter use the same previews.

## Delivery

1. Covalent's chat follower reads accepted Session entries belonging to the
   reply's run. A successful `mcp_call` or `view_image` can reference a preview
   minted by re:agent; a descriptor inside MCP `structuredContent`, a model's
   arguments, a URL, or an arbitrary tool's JSON cannot name a cache object.
   This does not change consent, replay an invocation, or modify the model's
   input or output. Generated images still use their original file display.
2. The capture bridge checks the descriptor, file ownership and permissions,
   digest, size (up to 512 KiB), and decoded PNG dimensions (up to 2048 on either
   side). It accepts only the normalized static PNG, not original files or
   user-supplied paths. Each reply is limited to 24 captured previews, at most
   8 from any call. Missing, corrupt, unsupported, and omitted images do not
   fail the reply.
3. The existing activity transaction stores the binary preview in Covalent's
   SQLite database and attaches its opaque ID and dimensions to the call. Only
   the resulting metadata travels in live activity, the final message, and
   history. The authenticated media route matches both chat and image IDs and
   serves `image/png` with `nosniff` and `no-store`. Captured previews survive
   re:agent cache cleanup, and deleting a chat removes Covalent's copy. The
   upstream cache and backups are separate; keep the data directory private.
4. Chat renders the previews alongside the assistant's reply, outside collapsed
   activity, in call order and then result order. The iOS app uses the same web
   thread. A missing media response or an upstream omission has an inline
   notice. The call ID and tool are retained; when available, an MCP server
   alias and tool name are shown. For a single MCP image, `structuredContent`
   may supply `label` (short plain text without paths, URLs, or markup) and
   `captured_at_ms` (Unix milliseconds), both optional and supplied by the tool.

## Runtime dependencies and limits

- re:agent admits up to eight images per MCP result within an aggregate
  8 MiB decoded-input budget. For one admitted image it also publishes
  `data.preview` for older clients. Covalent uses this field only when the
  array is absent. It does not recover discarded images or fetch remote links.
- The read bridge uses the pinned runtime's private, content-addressed cache
  layout because Session API entries do not offer a typed preview reader. A
  supported upstream API should expose ordered, run-scoped preview references
  and bytes separately from result text. Current entry payloads are clipped;
  Covalent reads only complete top-level fields and complete leading members
  of a clipped `previews` array. The array's omitted tail is reported inline.
  Fields beyond the prefix cannot be recovered. Missing labels or MCP names
  fall back to the local tool name or an ordinal, without guessing from result text.
- Existing chat rows are not backfilled. This applies to new results in the
  Covalent chat thread, not the separate coding-session transcript. Inline
  previews are not spoken in voice mode.

## Regression checks

`cargo test tool_images` covers actual single-image MCP/HTTP delivery and
synthetic normalized multi-image results, including ordered persistence and
reload after cache cleanup. From `web/`,
`npm run test:browser -- tool-images.spec.ts` checks the thread on laptop and
phone viewports, including live and reloaded images, order, and a missing
preview. No private camera data is required.

`cargo test mcp_multiple_images_from_one_result_stream_in_order_and_survive_reopen`
verifies that two images from the same tool result reach the fake model and
Covalent in order.
