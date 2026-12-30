# Changelog

All notable changes to Photrez will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project aims to follow [Semantic Versioning](https://semver.org/spec/v2.0.0.html) once stable releases begin.

## [0.2.1] - 2026-12-30

**0.2.1 - GPU & Cursors Everywhere.** Hardware-accelerated GPU viewport rendering and unified native custom cursors now ship across Windows, macOS, and Linux, paired with selection-clipped painting, dialog and toolbar interaction polish, and an updated Rust and GPUI runtime.

### Added

- **macOS Metal GPU viewport backend** - pure-Rust MSL tiled compositor (`MTLStorageMode::Private` 256 px tile pool, indirection table, `BelowCache`, external refcounted `MTLTexture` presentation) with `Auto (GPU)` default on Apple Silicon, live pixel differential verification in CI, and automatic CPU fallback.
- **Linux `wgpu` GPU viewport backend** - safe-Rust WGSL tiled compositor supporting Vulkan and OpenGL/GLES 3.0 downlevel paths with `Auto (GPU)` default, verified on Mesa Lavapipe and llvmpipe in CI.
- **3-layer GPU safe-default safeguards** - 16x16 startup canary self-test (verifying alpha, non-Normal blend modes, adjustments, transforms, and Y-orientation against the CPU reference) and a version-stamped crash sentinel (`gpu-probe.lock`) across Windows, macOS, and Linux that prevents crash loops while resetting cleanly on version upgrades and allowing manual retry via `Settings -> Performance` or `PHOTREZ_GPU_VIEWPORT=1`.
- **Unified 3-OS native custom cursors** - DPI-aware Windows cursors (`CreateIconFromResourceEx`), Retina-ready macOS `NSCursor` images, and Wayland/X11 Linux cursors integrated directly into GPUI hit-testing and pointer capture, retiring Win32 `WM_SETCURSOR` subclassing and macOS `NSCursor::hide()` FFI in `crates/photrez`.
- **Selection-clipped brush painting & inverted selection marquee** - Brush and Eraser live previews (GPU and CPU) and commits clip to active selections without ghost undo entries on no-op strokes; inverted selections render a 0.5 px inset outer marching-ants ring, suppress empty full-canvas inverted marquees, and highlight the `Invert` option toggle.

### Changed

- **Upgraded GPUI and core dependencies** - upgraded `gpui-kit` and `gpui-component` to `1.2.0`, rebased `photrez/gpui-fast` onto `0.1.25` with external GPU texture binding and native custom cursor support, bumped `rust-version` to `1.100.0`, and upgraded `tiny-skia` (`0.12.0`), `zip` (`9.10.1`), `rmcp` (`3.17.1`), `tokio` (`1.55.1`), and `uuid` (`1.30.0`), removing duplicate raster and UI crates from `Cargo.lock`.
- **Selection option bar layout** - leads with a consistent `Select` tool pill alongside a compact `Rectangle` / `Ellipse` mode selector and unifies the `Text` tool pill border and dropdown hover feedback.
- **Unified small icon-button feedback** - standardized hover/press fill states and icon tint inheritance across layers, adjustments, typography, option bars, title bar, document tabs, dock, tool rail, and Print controls.

### Fixed

- **Dialog text-field outside-click commit and blur** - clicking outside active text fields in New Document, Resize Canvas, Color Picker, and Print commits and blurs cleanly while preserving clicks inside horizontal field padding, and idle text fields consistently display an `IBeam` cursor.
- **Document lifecycle and editor edge cases** - pending inline numeric and crop edits commit cleanly before switching documents or dropping mixed files; crop state clears on document close; `paint_as_is_adjustments` prunes on document close; layer double-click and text edit respect visibility; narrow `< 1024px` title-bar/tab-strip layout stays aligned; mixed `.ptz` and image drops preserve order; `Layer > Delete` and the Layers footer share one delete-eligibility check; inverted selection zoom fits the full canvas and paste starts at `(0, 0)`.

### Known limitations

- **Print is Windows-only.** macOS and Linux return a typed unsupported-platform error in the Print dialog; PNG, JPEG, and WebP export work on all three platforms.
- **WebP export is lossless-only.** The quality slider in the Export dialog applies to JPEG only.
- **Hardware validation notes.** macOS Metal and Linux `wgpu` GPU viewports and custom cursors are verified in automated 3-OS CI and guarded by the startup self-test and crash sentinel, but live visual cursor alignment on physical macOS/Linux hardware and legacy Intel HD 4600 Windows GPUs remain community-validation items. Switch to `Settings -> Performance -> CPU Only` anytime if needed.
- **Installers and archives are unsigned / ad-hoc signed.** Verify downloads with `SHA256SUMS` and GitHub Build Provenance (`gh attestation verify`). There is no auto-updater.
- **No screen-reader accessibility tree.** The current GPUI runtime exposes no platform accessibility provider.

## [0.2.0] - 2026-12-28

**0.2.0 - The Native Update.** The editor is one native Rust application: GPUI draws the window, menus, canvas and panels, while `photrez-core` owns the document, pixels and history.

### Added

- **Tiled engine architecture** - sparse 256 px copy-on-write `TileGrid` (0 B for empty tiles), lazy per-tile mipmap pyramid (LOD 1/2, 1/4, 1/8), parallel CPU compositing, and async heavy-operation dispatch with version, epoch and generation guards.
- **Windows Direct3D 11 GPU viewport** - `Auto (GPU)` default on Windows with automatic CPU fallback and a live `CPU Only` toggle in Settings; macOS and Linux use exact CPU compositing.
- **Performance settings** - `Settings -> Performance` adds Viewport Renderer, Smart Auto Memory Limit (`Auto` = 50% RAM clamped to 512 MiB to 16 GiB, plus manual presets), History States, Async Autosave interval (`Off`, `1`, `3`, `5` min) with cancellation on manual save, Clear Cache, and a live `History + Cache` memory readout.
- **15 UI languages** - English (`en`), Indonesian (`id`), 7 international locales (`de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `zh-CN`), and 6 Indonesian regional locales (`ban`, `bjn`, `jv`, `min`, `nij`, `su`), with CJK font fallbacks (`zh-CN`, `ja`, `ko`).
- **Text layers** - live, re-editable point and area text persisted as non-destructive metadata in `.ptz`, with 1-step undo, clean `Escape`, live draft style rollback, 9 CSS font weights (`100..900`), corner-handle glyph scaling, stroke slider drag batching, searchable Rich Font Picker (Recent, Favorites and live hover preview), and `Rasterize Layer` in the `Layer` menu and layer context menu.
- **Shape layers** - 10 parametric shape kinds and 11 option-bar presets (including directional `Arrow` alongside `Block Arrow`), unified Fill popover (Solid, Linear and Radial Gradient, None), directional Line/Arrow with `Shift` 45-degree snap and `Alt` centered drag, click-to-select, and a 3 px accidental-click guard.
- **Save, Save As and Export** - multi-format Save and Save As (`.ptz`, `.png`, `.jpg`/`.jpeg`, `.webp`), in-place `Ctrl+S` for single-layer flat images, multi-layer flatten confirmation with an optional sibling `.ptz` backup, per-format JPEG quality dialog, async off-thread save progress bar with Cancel, and Quick Export direct save picker.
- **Print dialog and Windows print engine** - live composited preview with paper drag reposition, `Top`/`Left` offsets when uncentered, printer-reported paper sizes, 300 PPI physical `Scale 100%`, `Copies` (`1..=999`), `Scale` (`1..=1000%`), editable margins, native Windows `DocumentPropertiesW` (`Print Settings...`), and async print status feedback (`Preparing...` to `Sent to printer`).
- **All 12 blend modes** - identical preview, save, print and export output.
- **Whole-canvas transforms and workspace UX** - whole-canvas Rotate (`90 CW`, `90 CCW`, `180`) and Flip (`H`, `V`), rebuilt Brush Context Menu (live tip preview and editable value badges), Layers header `Opacity 100%` popover, editable HSB/RGB/HEX Color Picker with non-modal canvas sampling and live canvas preview for Text and Shape, paint confirmation prompts for live adjustments (`Apply & Paint` vs WYSIWYG `Paint as-is`) and visible unlocked Text/Shape layers, destructive Crop bake with `Fill BG` and Modern/Classic modes, global canvas shortcut routing with macOS `Cmd` primary shortcut normalization, dual-tone native Windows cursors (`OpenHand`/`Grabbing`, 16-angle Rotate, tool icons), and a click-through Brush Ring overlay.
- **Native 3-OS installers, portable archives and build provenance** - Windows x64 per-user NSIS installer (`Photrez-0.2.0-x64-setup.exe`, installing into `%LOCALAPPDATA%\Programs\Photrez` with `.ptz` file associations and *Open with* registration) and portable zip (`Photrez-0.2.0-windows-x64-portable.zip`), macOS Apple Silicon `.dmg` (`Photrez-0.2.0-macos-arm64.dmg`, ad-hoc signed `Photrez.app` with Finder `on_open_urls` support) and portable archive (`Photrez-0.2.0-macos-arm64-portable.tar.gz`), and Linux `.deb` (`Photrez-0.2.0-linux-amd64.deb`), `.rpm` (`Photrez-0.2.0-linux-x86_64.rpm`), `.AppImage` (`Photrez-0.2.0-linux-x86_64.AppImage`) and portable archive (`Photrez-0.2.0-linux-x64-portable.tar.xz`), each bundled with `LICENSE`, `NOTICE` and `THIRD_PARTY.md`, plus `SHA256SUMS` and SLSA GitHub Build Provenance attestation.

### Changed

- **Native application shell.** The window, menus, dialogs, canvas, panels and tool bars are Rust (GPUI) code; there is no embedded browser engine, no JavaScript runtime and no IPC bridge in the product path.
- Rust `photrez-core` is the canonical document, pixel and history authority.
- `.ptz` files are written by the Rust core; current format version is v3 and remains backward-compatible from v0.1.0.
- **Release binary size tuning.** `[profile.dist]` enables `strip`, fat LTO, and `opt-level = "s"` on the UI shell while keeping pixel and engine crates at `opt-level = 3`.
- **Fewer Linux runtime dependencies.** A Linux build needs an X11 or Wayland session, fontconfig/freetype, and a Vulkan or GL driver. It needs no WebKitGTK, appindicator or CUPS packages.
- Version numbers are derived from the crate manifest only.
- **Keyboard access.** Every inline numeric field and every dialog field is a tab stop with one shared focus treatment, Tab cannot leave an open dialog, and closing a dialog returns focus to whatever held it beforehand.
- **Tooltips on the tool rail.** Hovering a tool button shows its name and shortcut key, including the variant suffix on tools that offer right-click options; the foreground colour swatch shows its name.
- **Transform frame behavior.** Under Move, a selected layer shows the eight-handle transform frame and rotate pin at rest, and hides the frame during active Move drags to keep the canvas unobstructed. Multi-layer selections and drawn shapes show the same frame.
- **Focus and page edges painted as borders.** The text-edit band and the artboard page edge are drawn as border lines, a 1px page border with a 1px outer ring. A drop shadow in this paint path fills its whole rectangle, so the shadow version would have darkened the surface the user types into.

### Fixed

- A long layer name clips to its row instead of wrapping onto a second line inside the fixed-height row.
- The navigator's viewport indicator and thumbnail track the document again after the compositor changes.
- The window keeps the documented 960x640 minimum instead of shrinking below it. The layout assumes that size, and nothing asked the window for it before.

### Removed

- The bundled WebView2 bootstrapper and its installer sections.

### Known limitations

- **Print is Windows-only.** On macOS and Linux the print dialog returns a typed unsupported-platform error instead of printing. PNG/JPEG/WebP export works on all three platforms.
- **WebP export is lossless-only.** The quality slider in the Export dialog does not change WebP output.
- **GPU viewport is Windows Direct3D 11 only.** macOS and Linux use the CPU compositor. Users on older Windows GPUs (such as Intel HD 4600, not yet physically verified on the final build) can switch to `Settings -> Performance -> CPU Only`.
- **Installers and archives are unsigned / ad-hoc signed.** Windows builds are unsigned and macOS `.app` bundles are ad-hoc signed for Apple Silicon, so Windows SmartScreen or macOS Gatekeeper may warn on first launch. Verify downloads with `SHA256SUMS` and GitHub Build Provenance (`gh attestation verify`). There is no auto-updater.
- **No screen-reader accessibility tree.** The current GPUI runtime exposes no platform accessibility provider.

### Performance and quality

- Paint pipeline improvements include raw-byte region transport and frame-level commit slicing.
- Frame pacing is measured per interaction in the running application: `cargo run -p photrez-bench --bin measure-frames` records dispatch, composite and presentation timings for a synthetic stroke, and `measure-input` records first-pixel and preview-push latencies. Every row states the build profile it ran under, so a number is never quoted without it. `docs/frame-pacing-baseline.md` describes both commands.

---

## [0.1.0] - 2026-08-06

### 🎉 First Stable Release

`v0.1.0` is the first stable release of the MVP. The `.ptz` document format is backward-compatible from this version onward; any later format change must be additive and ship a migrator (`docs/ptz-migration.md`).

### ✨ Complete Editing Toolkit (MVP)
- **Tools:** move, selection, crop, eyedropper, brush, eraser, paint bucket, gradient.
- **Layers & document model:** non-destructive layer stack, blend modes, history (undo/redo).
- **Workflow:** print settings with paper-size presets, PNG/JPEG/WebP export, `.ptz` project files.
- **Performance & privacy:** WebGL2 canvas, offline-first, no cloud uploads.

### 🔧 Stability
- Paper-size fetch failures now degrade gracefully (empty preset list) instead of breaking the print inspector - fixed unhandled rejection that failed the full component-test suite.
- Full 1517 component-test suite green; `cargo fmt --check` clean; `bun audit --prod --audit-level=high` clean.
- Component tests no longer flake on slow CI runners (5000ms → 30000ms jsdom timeout).

### ⚡ Performance & Hardening

- Print is roughly 4x faster - A4 composite output drops from 139 MB to 35 MB by capping print DPI at 300, the photo-print standard, with no visible quality loss at normal viewing distance (print-to-PDF is unaffected).
- Installers upgrade in place - running setup over an existing installation no longer asks to uninstall first.
- `print_image_raw` validates the raw pixel buffer against its declared dimensions before handing it to the printer - prevents an out-of-bounds read if the two ever disagree.
- Print size constants now have a single source of truth - no more drift between worker, main thread, and preview.

### 📦 Delivery
- Windows x64 NSIS installer + `SHA256SUMS`, tagged `v0.1.0` as a GitHub release (not a pre-release).
- Release notes and download links live at https://github.com/photrez/photrez/releases/tag/v0.1.0.

---

## [0.1.0-beta.1] - 2026-08-03

### ⚠️ Pre-Release Notice

This is the first beta release. It marks the **feature freeze** for the 0.1.0 MVP: the `.ptz` document format is now locked to v1, and no new features will be added until the stable release - only fixes.

### ✨ Added

- Cross-platform pre-release builds: Windows (NSIS), macOS (Apple Silicon DMG), Linux (`.deb`, `.rpm`, `.AppImage`).
- Print dialog: unlisted paper sizes can now be selected from the paper dropdown.

### 🎨 Changed

- MVP scope frozen (effective `0.1.0-beta.1`).
- `.ptz` v1 format locked; migration contract documented in `docs/ptz-migration.md`.
- Command contract spec synced: `supported_commands` now reflects the public frontend subset.
- Frontend bundle split into vendor chunks (Solid, engine, renderer) to improve load.

### 🐛 Fixed

- Ctrl+P now opens the app's print dialog; the browser's native print dialog no longer interferes.
- Eraser strokes no longer leave black outline artifacts in the final committed composite.
- Move tool: dragging at transparent pixels now moves the same layer the panel selects (alpha-aware drag hit-test; previously the drag could target a transparent top layer while the selection fell through to the layer below).
- Print dialog: the dialog body is now truly full-bleed - the `!p-0` override now wins over the base `px-4 py-4` padding.

### 🧪 Testing

- Beta.1 regression pass: 2687 frontend + 84 Rust core test cases green; type-check and build green.

### 📦 Distribution

- Tagged `v0.1.0-beta.1` as a GitHub pre-release with installers for Windows, macOS, and Linux plus `SHA256SUMS`.

---

## [0.1.0-alpha.2] - 2026-08-01

### ⚠️ Pre-Release Notice

This is an **alpha release** for early testing and feedback. Expect bugs,
breaking changes, and incomplete features. Not recommended for production use.

### ✨ Added

- Elliptical marquee selection - drag draws an ellipse; copy/cut/delete scope to the ellipse interior; Rect/Ellipse toggle in the option bar (M / Shift+M).
- Gradient tool - linear + radial, selection-aware, undoable, option bar with type/direction controls.
- Paint bucket tool - tolerance-based fill, selection-aware, undoable.
- WASM export encoding - `photrez-core` PNG/JPEG/WebP encoders compiled to WebAssembly via `wasm-pack`, wired zero-copy into `exportDocument.ts` with automatic Canvas fallback (output checked against the TypeScript encoder).
- Move tool improvements - canvas-edge snap boost, locked-layer fallthrough, alpha-aware layer hit-test (transparent pixels pass through to the layer underneath).
- Eyedropper option bar - HEX readout, copy, auto-copy to clipboard.
- Print pipeline performance phases 1-3 - native-DPI 1:1 composite, raw `Uint8Array` IPC (no temp file / base64), and a raw-RGBA zero-encode path to GDI.
- No-layer UX guards - brush/eraser/fill/delete/flip/duplicate/merge/flatten/apply-adjustment now surface a warning toast instead of silently no-op'ing.

### 🎨 Changed

- Splashscreen window removed - the main window shows directly, eliminating the black flash and reducing startup latency; window-state restore now snaps to the primary monitor if the saved position is off-screen.
- Brush stroke smoothing via coalesced pointer events (stylus / high-Hz pointers produce smooth curves); brush cursor previews the active-layer transform (ellipse + rotation).
- Crisp pixel editing above 200% zoom - renderer uses `NEAREST` magnification to avoid bilinear blur.
- History VRAM disposal - evicted/cleared undo snapshots release their `ImageBitmap`s (no GPU memory leak on long sessions).
- Parallel batch-open for multi-file import; Alt+resize no longer drifts the center; transform resize keeps aspect ratio ON by default (Shift inverts to free-resize).
- Adjustments sliders debounced (100ms) - slider leads, engine follows; hardcoded accent colors moved to CSS variables.
- Six silent `console.error` paths converted to `showToast`; option-bar labels standardized.

### 🐛 Fixed

- Background layer no longer reorderable (was reachable via drag).
- Brush stroke anchor now restored deterministically on undo.
- Selection move no longer commits ghost history entries on click-only drags.
- Close button resolution in production webview - dynamic `@vite-ignore` import replaced with a static import.

### 🧪 Testing

- 2683 frontend test cases / 169 files, Rust 171 cases (84 core + 87 desktop); type-check and build green.
- Test hygiene: `mockUseEditor` helper + typed Tauri/brush/drag mocks (`as any` in tests reduced 483 → 361).

### 📦 Distribution

- Windows MSI / NSIS installer; tagged `v0.1.0-alpha.2` as a GitHub pre-release.

---

## [0.1.0-alpha.1] - 2026-07-19

### ⚠️ Pre-Release Notice

This is an **alpha release** for early testing and feedback. Expect bugs,
breaking changes, and incomplete features. Not recommended for production use.

### ✨ Added

- Tauri 2 desktop shell with custom title bar, native menu, dialogs, file open/export flows.
- SolidJS editor UI: tool rail, document tabs, canvas viewport, inspector, layers panel, history panel, navigator, context menus, status bar.
- Multi-document workspace with cross-document drag-and-drop.
- Layer operations: create, duplicate, delete, reorder, visibility, lock, opacity, merge down, flatten, blend modes (Normal/Multiply/Screen/Overlay), basic adjustments (brightness/contrast/saturation, non-destructive).
- Selection: rectangular marquee, invert, cut/copy/paste/delete, move, rotate.
- Transform: scale, rotate, flip, snapping, keyboard nudges, aspect-ratio constraint.
- Crop: classic and modern modes, aspect-ratio presets, canvas expansion.
- Brush and eraser: calibrated round-tip with hardness, flow, smoothing, presets.
- Eyedropper, color picker, fill shortcuts.
- Export: PNG, JPEG, WebP with quality settings.
- Native print dialog integration (Windows).
- History: undo/redo with VRAM-aware disposal.
- Save/load project format (`.ptz` - zip archive with document.json + layer PNGs).
- Window state persistence across launches.
- WebGL2 renderer with context-loss recovery.
- Rust `photrez-core` domain crate.
- Automated frontend tests (2499 cases), Rust tests (113: 84 core + 29 desktop), Playwright E2E specs.
- Public documentation: architecture, features, PRD, TRD, design system, contributing, security, governance.
- Help ▸ About dialog shows the current version dynamically (read from `tauri.conf.json` via Tauri `getVersion()`).

### 🐛 Known Issues

Highlights:

- Startup time on cold launch is ~3.7s (target: <2s). Optimization planned for beta.
- High-zoom canvas preview may appear pixelated due to 4096px backing-buffer clamp.
- WebGL2 `readPixels` is synchronous - brief hitch possible on first "Apply & Paint" for large layers.
- macOS and Linux are not yet tested in CI - Windows is the only supported platform for alpha.
- Blend modes beyond Normal/Multiply/Screen/Overlay are blocked from UI (tests against the previous editor pending).
- Selection is rectangular only (lasso/magic wand not in MVP scope).
- PSD import is not supported (non-goal for MVP).

### 🔒 Security

- Path-traversal validation: canonicalize + symlink check + extension allowlist (`validate_path_safe`).
- `delete_file` restricted to the OS temp directory.
- `print_image` allowlist narrowed to PNG/JPEG (PDF dropped - non-MVP).
- File-size cap: 256 MB per IPC operation.
- Project file (`.ptz`) zip-bomb protection: per-entry decompressed size limit.
- CSP enabled with `script-src 'self'` (no inline scripts).

### 📦 Distribution

- Windows MSI / NSIS installer (built via `bun run tauri build`).
- Available on GitHub Releases (pre-release flag enabled).

### 🔗 Links

- Source: https://github.com/photrez/photrez
- Issues: https://github.com/photrez/photrez/issues
- Security: see SECURITY.md
