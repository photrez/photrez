## Summary

High-resolution paint and heavy-operation responsiveness for large documents:

- The CPU compositor pre-rejects Shape and Text layers outside the requested region, using exact Shape bitmap bounds and a conservative Text layout bound, so Eyedropper samples and brush preview tiles never rasterize untouched glyph or shape layers.
- Brush drags preview through the GPU frame by merging the live stroke over canonical tiles incrementally; the CPU fallback composites at display scale. Committed brush tiles prewarm their display mips.
- Shape drag previews rasterize at display scale and stretch back over the document rectangle; live text drafts skip display-mip builds while committed text stays warm.
- Empty layers start zero-tile sparse, tab switches install a placeholder while the GPU composes, and canvas remap, destructive-crop discard and gradient kernels run in parallel.
- Large-layer gradient, bucket, fill, merge, flatten, stamp, adjustment and canvas rotate/flip jobs run in the background, guarded by document version, layer epoch and a job generation, with a non-blocking status label.

## Verification

- `cargo run -p xtask -- ci` green: 2,271 tests, 14 skipped, doc tests, fmt and three clippy variants.
- `cargo check --target x86_64-pc-windows-msvc -p photrez` green.
- `cargo deny check` and `cargo machete` green; `Cargo.lock` unchanged.
- New coverage: off-region Shape/Text pre-reject, display-scale Shape preview, incremental GPU stroke override, display-scale CPU brush preview, background gradient apply, stale background result discard, sparse empty layer, placeholder tab switch.
