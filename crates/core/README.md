# photrez-core

`photrez-core` is the workspace-internal authority for the persistent project,
the live document, pixel ownership, history, and CPU rendering. The crate is not
published (`publish = false`). The `protocol` module is the stable facade the
application uses.

## Owns

- The canonical per-layer pixel buffers, tile patches, and copy-on-write state.
- One history stream per document, including the metadata and pixel halves of a
  step.
- Command dispatch, structural and canvas operations, and the pixel document owner.
- One CPU compositing call path: this crate calls `photrez-render` and implements
  its `RenderInput`. The paint rasterizer and brush geometry the tool path uses
  are `photrez-raster` modules.

The persisted content model and its `DocumentView` live in
`photrez-document`; the pixel buffers, kernels, paint rasterizer and brush
geometry in `photrez-raster`; the `.ptz` envelope, its writers and readers, and
the image codecs in `photrez-format`; and the compositor in `photrez-render`.
Each is re-exported here so this crate stays the single entry point the
application imports.

## Does not own

- The document content model types themselves (see `photrez-document`).
- GPUI state, views, input policy, or window lifecycle.
- File I/O, save streams, autosave, printing, or platform adapters.
- A second document store or a second history cursor.
- A layer type of its own: `render` reads `PtzLayer` and must not define one.

## Module boundaries

- `engine` owns the live document: `DocumentCore`, its history stream, command
  dispatch, the structural and canvas families, and the structural-sharing
  `LayerSet`. `document` is only the re-export of `photrez-document`.
- `raster` holds the sparse canonical tile grid, the copy-on-write state
  snapshot, the compute kernels, and the paint and brush geometry. It uses no
  `engine`, `document`, `pixel`, `wire`, or `protocol` type, and an inherent
  method of a raster type lives in `raster`.
- `pixel` holds the standalone document owner, `Document`, and the test-only
  byte accounting. It may use `raster`, never the reverse, and it re-exports
  `photrez-format`'s `export` so the host's save path keeps one entry point.
- `wire` may use `document` and `raster::tile`. It must not use `pixel`,
  `engine`, or `ptz`.
- `engine` may use `document`, `raster`, `render`, and `wire`. It must not use
  `pixel`: `pixel::document` is the only pixel module allowed to use `engine`,
  never the reverse.
- `ptz` is a re-export surface only: it must not gain a `use crate::` line,
  because `photrez-format` may not look back into core.
- `pixel::byte_accounting` is test-only and reads `EntryPayload`; it does not
  reach `engine::state`.
- `render` is its own package (`photrez-render`) and composites through
  `render::input::RenderInput`, which `pixel::Document` implements here.
  Compositing must not gain a document, store, or history import: that would
  put the canonical mutable buffer inside the render package.
- `protocol` may use `engine` and `document`; neither may use `protocol`.
- `raster::paint` and `raster::brush` must not use `engine` or `document`.
- If a change creates a dependency cycle, move the shared type to a leaf module
  before continuing.

## Invariants

- The tile edge is 256 (`raster::state_node::TILE`).
- The sparse 256 px copy-on-write `TileGrid` is the sole canonical byte source.
  A blank tile is `None` and holds zero bytes. Do not add a row-major mirror or
  move pixel reads onto a second store; `to_row_major()` is for cold I/O only
  (`.ptz` save/load, export, print) and for whole-layer host reads. Per-tile
  display mips are derived accelerators, never canonical: they do not feed
  commit, save, export, print, CLI, MCP, or byte accounting.
- `.ptz` field names and error codes do not change.
- The move-commit interval and synchronous document opening stay unchanged.
- Tile copy-on-write identity and one-step metadata plus pixel undo do not
  change.

## Naming

- `DocumentVersion` is a leaf alias in `wire::command.rs`; `ResourceId` is one
  in `photrez-document/src/identity.rs`.
- The layer value is `PtzLayer`; `DocumentView<'a>` is its borrowed, `Copy`
  read view. There is no second layer type in `render`.
- Persisted model: `PtzDocumentContent`, `PtzLayer`, `PtzDocument`.
- `canonical` and `shadow` are not synonyms for the persisted model or a second
  authority. Use the names above.

## Known limits

- `raster` is its own package (`photrez-raster`). Core's reach into it is a named
  contract, not an open door: `state_node`, `tile::TilePatch`, and
  `layer::PixelLayer` with its grid reads. Do not add a path through it without
  a caller that needs it, and keep `protocol` free of the write path.
- `Document` keeps its layer map and history private. Add a typed method instead
  of widening a field.
- `pixel::document -> raster::paint::raster` is a real composition edge. Do not
  extend it.

## Test

```text
cargo test -p photrez-core
```

The crate has no GPUI dependency. Use this command for logic changes. The
application suite owns the production wiring tests. File and test layout follow
`docs/CONVENTIONS.md`. The Cargo integration tests under `tests/` are
benchmark-style targets; keep them there.
