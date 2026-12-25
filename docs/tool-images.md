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
  Covalent reads only complete top-level fields and complete leading members
  of a clipped `previews` array. The array's omitted tail is reported inline.
  Fields beyond the prefix cannot be recovered. Missing labels or MCP names
  fall back to the local tool name or an ordinal, without guessing from result text.
- Existing chat rows are not backfilled. This applies to new results in the
  Covalent chat thread, not the separate coding-session transcript. Inline
  previews are not spoken in voice mode.

## Upstream handoff: multiple images in one MCP result

Covalent pins [satmihir/re-agent](https://github.com/satmihir/re-agent) at
`b90d5aef3192102ca91e61492d475aed010a9242` in `Cargo.toml` and `Cargo.lock`.
In that revision, `rust/src/mcp/discovery.rs::call_outcome` selects the first
image block and drops the others before publishing the outcome;
`rust/src/image_context.rs::tool_references` also only reads `data.preview`.
Neither Covalent nor Session entry replay can recover the discarded blocks.
The follow-up requires changes in a separately approved re:agent worktree:

1. In `mcp/discovery.rs`, validate the complete MCP result shape as today, then
   use the existing MIME/base64 checks and `images::prepare`/`store` for each
   admitted image in content order. Preserve the single-image outcome and
   model-facing text budget. Emit only `data.preview` for a single accepted
   image, or only ordered `data.previews` for two or more. Array members are the
   same immutable descriptor objects as `preview`; optional per-image metadata
   can use `{preview, label?, captured_at_ms?}`. These keys are runtime-owned,
   not forwarded from remote `structuredContent`. Do not emit bytes, URLs, or
   paths. Keep the descriptor list early in the bounded Session observation;
   leave space for it and omission markers within the 32 KiB outcome budget.
2. Keep the 12 MiB image-enabled MCP exchange limit (`mcp/protocol.rs`), the
   8 MiB compressed per-image limit, and the existing decoder/pixel limits.
   Use a per-result aggregate budget (proposed: at most 8 image decode attempts
   and 8 MiB of base64-decoded input across them), so a maximum-size single
   image still fits. At 512 KiB per preview the result can retain at most 4 MiB
   of normalized PNGs. Process images serially. An unsupported or invalid
   payload, or an exhausted budget, marks `omitted: ["image", …]` without making
   an otherwise successful call fail. A malformed MCP result and `isError`
   retain their existing behavior; don't publish media from either.
3. In `image_context.rs`, extract the ordered list for successful MCP results
   (including their recognized `recall` envelopes) and retain the single
   descriptor path for existing sessions. Do not count duplicate projections
   of a field under both keys. OpenAI and Anthropic already iterate the
   reference list after the text part; check that they receive distinct pixels
   in order and that a single-image result is unchanged. Verify checkpoint and
   recall, trace redaction, model switching, context GC, and the existing cap of
   eight active previews per model request; do not raise that cap to fit a new
   result. Test disabled images, mixed text/valid/invalid media, and budgets.
4. After the runtime change lands on re:agent `main`, update
   [satmihir/reactor](https://github.com/satmihir/reactor) (currently pinned by
   Covalent at `8ad74b127184eaef7767ee5fba0af1144cafc2da`) to that same re:agent
   revision. Once reactor `main` uses it, follow `bump-reagent` to move both
   Covalent pins together and regenerate `Cargo.lock`. Updating only the direct
   pin would compile two incompatible copies of re:agent. Do not pin an
   unpublished or temporary branch commit.

## Regression checks

`cargo test tool_images` covers actual single-image MCP/HTTP delivery and
synthetic normalized multi-image results, including ordered persistence and
reload after cache cleanup. From `web/`,
`npm run test:browser -- tool-images.spec.ts` checks the thread on laptop and
phone viewports, including live and reloaded images, order, and a missing
preview. No private camera data is required.

The strict loopback regression is ignored until the runtime bump. After
bumping, run `cargo test mcp_multiple_images_from_one_result_stream_in_order_and_survive_reopen -- --ignored`
and then remove its ignore marker. This check must verify two images from the
**same** tool result reach the fake model and Covalent in order, not just that
two separate tool calls can each produce a preview.
