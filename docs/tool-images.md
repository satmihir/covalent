# Inline tool images

MCP image content already reached the model without reaching the chat. The pinned
re:agent validates the original (PNG, JPEG, or WebP), saves a bounded,
metadata-free PNG in its immutable preview cache, and publishes only a
`data.preview` descriptor in the accepted tool outcome. The model adapter
resolves that descriptor into a provider image block. Covalent used to turn an
MCP outcome into a status-only activity row; its separate image display covered
only files saved by `generate_image`.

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

- The pinned re:agent admits only the **first** image in one MCP result.
  Multiple calls in the same reply can each show a preview today. Covalent's
  ordered projection also accepts `data.previews` from an admitted producer
  (descriptors, or `{preview, label?, captured_at_ms?}` envelopes), but the
  runtime must expose the rest of a single MCP result before Covalent can show
  them. Covalent does not recover discarded images or fetch remote links.
- The read bridge uses the pinned runtime's private, content-addressed cache
  layout because Session API entries do not offer a typed preview reader. A
  supported upstream API should expose ordered, run-scoped preview references
  and bytes separately from result text. Current entry payloads are clipped;
  Covalent can read complete top-level fields present in the prefix, but cannot
  recover fields beyond it. Missing labels or MCP names fall back to the local
  tool name or an ordinal, without guessing from result text.
- Existing chat rows are not backfilled. This applies to new results in the
  Covalent chat thread, not the separate coding-session transcript. Inline
  previews are not spoken in voice mode.

## Regression checks

`cargo test tool_images` covers the normalized preview boundary and the live
MCP/HTTP path with synthetic JPEG, PNG, and invalid media. It checks the model
still gets image blocks, SSE/history carry only media references, and access,
reopening without the upstream cache, and deletion work as intended. From
`web/`, `npm run test:browser -- tool-images.spec.ts` checks the web thread on
laptop and phone viewports with synthetic PNGs, including live and reloaded
images, order, and a missing preview. No private camera data is required.
