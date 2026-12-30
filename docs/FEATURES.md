# FEATURES.md: Photrez

Current feature matrix for the native Photrez desktop application. Product
architecture lives in `ARCHITECTURE.md`; install and build commands live in
`README.md`. The application this one replaced, and the dated record of the
changeover, are preserved in the separate archived repository
[photrez/photrez-legacy](https://github.com/photrez/photrez-legacy); nothing
there is a current product claim.

Status legend: **Shipped** means reachable in the current native app; **Partial**
means reachable with the named gap; **Not implemented** means absent, either by design or
because it has not been built yet.

## Canvas and document

| Status | Capability |
| --- | --- |
| Shipped | Sparse 256 px copy-on-write `TileGrid` storage (0 B for empty tiles) with a lazy per-tile mipmap pyramid (LOD 1/2, 1/4, 1/8) and parallel CPU compositing in `photrez-core`. Windows (Direct3D 11), macOS (Metal), and Linux (`wgpu` Vulkan and OpenGL/GLES 3.0) default to `Auto (GPU)` guarded by a 16x16 startup self-test and crash sentinel with automatic CPU fallback and a live `CPU Only` toggle in Settings. |
| Shipped | Open and save layered `.ptz` projects carrying raster, shape and text layers, plus multi-format Save and Save As for `.ptz`, `.png`, `.jpg`/`.jpeg` and `.webp`. The `.ptz` writer emits `version: 3`, and opening accepts versions 1 through 3 so files from the earliest release open and write back at the current version. A missing or out-of-range version is refused. |
| Shipped | Import PNG, JPEG, WebP and BMP images (applying EXIF orientation on JPEG and valid WebP imports; PNG ignores EXIF orientation), with dimensions and memory checked against the 16384 px / 1 GiB product bounds before decoding. |
| Shipped | Pan and zoom the camera: wheel zoom anchored at the pointer, Space and middle-drag pan, Fit to Screen (`Ctrl+0`), Actual Size (`Ctrl+1`), `Ctrl+=`/`Ctrl+-` (with `Cmd` primary shortcuts on macOS). |
| Shipped | Multiple documents in a tab strip (up to 16 open tabs); each tab keeps its own camera; closing the last document shows the welcome card with quick presets. |
| Shipped | Whole-canvas Rotate (`90 CW`, `90 CCW`, `180`) and Flip (`H`, `V`) as one undoable core step, plus moving a raster layer with a live region-composited preview while dragging. |
| Not implemented | Adjustment layers and group layers: the production loader refuses them with a typed error; per-layer Basic Adjustments on raster layers are available. |
| Not implemented | PSD import/export. |

## Tools

| Status | Capability |
| --- | --- |
| Shipped | Ten-tool rail: Move (`V`), Selection (`M`), Crop (`C`), Eyedropper (`I`), Brush (`B`), Eraser (`E`), Paint Bucket (`G`), Gradient (`Shift+G`), Shape (`U`), Text (`T`), with an option bar for the active tool. |
| Shipped | Brush and eraser with separate size, hardness and strength plus flow and smoothing, six presets, a calibrated soft-edge profile, `[`/`]` size steps, Shift+`[`/`]` hardness steps, `Alt+RightDrag` size/hardness HUD, Shift-click straight lines, Shift-drag axis lock, Alt-hold Eyedropper sampling, and a rebuilt right-click brush menu over the canvas (live tip preview and editable value badges). A 20% alpha size ring follows the pointer and keeps a centre crosshair for the brush, with live GPU and CPU large-brush previews. On Windows the ring is a separate click-through layered window so moving it does not repaint the shell; other platforms paint the ring, and very large rings use the painted ring. On the Background layer the eraser paints the background swatch instead of erasing to transparent. |
| Shipped | Paint protection and confirmation prompts: `lock_transparency` blocks the eraser on non-Background layers and preserves alpha for Brush, Paint Bucket, Gradient and Fill; hidden layers block paint writes; painting on a layer with live Basic Adjustments prompts `Apply & Paint` (core bake) or session-remembered WYSIWYG `Paint as-is`; painting or filling on visible unlocked Text or Shape layers prompts to rasterize. |
| Shipped | Paint Bucket with tolerance, contiguous toggle and selection-aware fill; Gradient with linear/radial types, presets, reverse, Shift 45-degree angle snapping and a live distance/angle overlay during the drag. |
| Shipped | Shape tool with 10 parametric shape kinds and 11 option-bar presets (rectangle, ellipse, line, directional arrow, triangle, star, block arrow, heart, diamond, speech bubble, hexagon), a unified Fill popover (Solid, Linear and Radial Gradient, None), stroke controls, directional Line/Arrow with `Shift` 45-degree snap and `Alt` centered drag, click-to-select, and a 3 px accidental-click guard. |
| Shipped | Eyedropper samples the composited canvas on click or click-and-drag, shows the hex value, and offers an optional auto-copy preference. |
| Shipped | Crop with Modern and Classic interaction modes, destructive pixel bake (`Delete Cropped Pixels`) and `Fill BG`, handle resize, frame move, ratio presets and locking, Size mode at a 300 PPI base, straighten and quarter-turn controls, five composition guides (none, thirds, grid, diagonal, golden), arrow-key nudge (including rotated Modern nudge), `Ctrl+0` Modern-mode frame recenter, and per-crop undo. Apply, Enter, the bar button and double-click share one region resolver, and large destructive crops run asynchronously. |

## Layers and history

| Status | Capability |
| --- | --- |
| Shipped | Layers panel: add, delete, inline rename (double-click the name or `F2`; Enter or an outside click commits, Escape cancels), duplicate, merge down, merge selected, flatten, stamp visible, reorder, visibility eye on the row's leading edge, lock toggles (lock all and lock transparency), header `Opacity 100%` slider popover, blend mode and live row thumbnails. New layers are numbered sequentially (`Layer 1`, `Layer 2`); duplicates use the copy suffix (`Layer 1 copy`). Merge down keeps the lower layer's name; merge selected keeps the topmost selected name. A dragged row carries a compact pill with its thumbnail or `T` badge and a multi-selection count, and the drop paints one accent insertion edge on the valid side. |
| Shipped | Twelve blend modes (normal, multiply, screen, overlay, darken, lighten, colour dodge/burn, soft/hard light, difference, exclusion) composite identically on screen, save, print and export. |
| Shipped | Multi-layer selection by Ctrl-toggle and Shift-range in the panel or by marquee drag on empty canvas; batch delete/duplicate/merge and simultaneous canvas drag. |
| Shipped | Background-layer rules: pinned to the bottom, position/rotation locked, delete refused, renaming converts it to a normal layer. |
| Shipped | Undo/redo (`Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z`) executed by the core history, one entry per stroke or drag gesture; the History panel lists labelled rows and jumps to any point. |
| Shipped | Per-layer Basic Adjustments (brightness, contrast, saturation) whose sliders commit one history entry per drag through the core command. |
| Shipped | The five undeveloped adjustment groups (Tone Curve, HSL, Color Grading, Detail, Lens Corrections) open and close on their header, each independently, and the opened group shows the dashed In Development card with its description. |

## Selection and transform

| Status | Capability |
| --- | --- |
| Shipped | Rectangular and elliptical marquee with Shift (constrain) and Alt (from center), Select All (`Ctrl+A`), Deselect (`Ctrl+D`), Invert (`Ctrl+Shift+I`, with an outer marching-ants frame and active `Invert` toggle), painted as marching ants. Brush and Eraser live previews (GPU and CPU) and commits clip to the active selection. |
| Shipped | Selection option bar reads the committed selection and edits X/Y/W/H/angle through core history; a rotate pin turns the selection with Shift snapping to 15 degrees; `Ctrl+T` toggles the transform chrome. |
| Shipped | Cut/copy/paste/delete pixels of a selection (`Ctrl+X`/`Ctrl+C`/`Ctrl+V`/`Delete`); paste creates a new layer, and a copied selection can be pasted into another document. |
| Shipped | Move-tool layer drag with snapping to layer and canvas edges/centres plus guide lines, Alt to disable, arrow-key nudge (1 px, 10 px with Shift). |
| Shipped | Layer transform frame with eight resize handles, a fixed-screen rotate pin, flip, reset and a distance/size HUD that follows the pointer at fixed screen scale. Under the Move tool, the frame shows at rest for a selected layer or multi-layer selection, and hides during active Move drags to keep the canvas unobstructed. |
| Shipped | Opacity-aware hit testing: clicking a transparent corner falls through to the layer beneath; text and shape layers select by their box. |

## Text

| Status | Capability |
| --- | --- |
| Shipped | Text tool (`T`): click starts an empty point-text session (drag creates an area-text box); typing is WYSIWYG through the document's own rasterizer; `Ctrl+Enter` or click-away commits one core history entry and names the layer from its content; Escape cancels cleanly with live draft style rollback; an empty buffer is discarded. |
| Shipped | Text option bar and Properties typography branch carry a shared searchable Rich Font Picker (system and bundled faces, Recent, Favorites and live hover preview), size, 9 CSS font weights (`100..900`), alignment, colour, and a stroke popover (width with slider drag batching, colour, outside/center/inside); line height and tracking appear in edit mode. |
| Shipped | Text rendering covers point and area text with fill, stroke, weight, italic, underline, strikethrough and direct corner-handle glyph scaling in one history entry; golden PNGs pin the measured cases. |
| Shipped | Text layers persist as re-editable metadata in `.ptz` and stay parametric across document boundaries. |
| Shipped | Rasterize a text or shape layer from `Layer > Rasterize Layer` or the layer context menu: the rendered bitmap becomes the layer's own pixel content in one history entry, the layer then composites from those pixels, and it is no longer re-editable as text or a parametric shape. Invalid text parameters (such as a non-finite size) are refused with a typed error. |

## Colour

| Status | Capability |
| --- | --- |
| Shipped | Foreground/background swatches on the tool rail with swap (`X`) and reset (`D`). |
| Shipped | Colour picker: saturation/value box and hue strip with pointer capture (a drag released outside keeps tracking), six editable HSB/RGB fields plus six-digit HEX entry, non-modal canvas sampling, live canvas preview for Text and Shape layers, 1-step OK/Enter commit, and clean Cancel/Escape/outside-click revert with 0 history entries. |
| Shipped | The picker targets the right thing by context: the paint foreground/background, the selected text layer's colour in edit mode, or a shape's fill/stroke colour. |

## Dialogs and export

| Status | Capability |
| --- | --- |
| Shipped | One shared dialog shell: titlebar with a real close button, body, actions footer; Escape and the close button run each dialog's own dismissal. |
| Shipped | New Document dialog with category tabs (Paper, Social Media, Web & Video, Photography), a preset grid, and a Name/Width/Height/Unit/Background form; defaults to 1080x1080 white. |
| Shipped | Unit-aware dimension fields (px/in/cm/mm/pt at 96 DPI) shared by New Document and Resize Canvas, with the aspect lock deriving the linked dimension. |
| Shipped | Resize Canvas dialog with unit selects, Keep-proportions lock and maximum-dimension warning. |
| Shipped | Settings dialog chooses among the 15 shipped UI languages and configures Performance: Viewport Renderer (`Auto (GPU)` / `CPU Only` on Windows, macOS, and Linux), Smart Auto Memory Limit (`Auto` = 50% RAM clamped to 512 MiB to 16 GiB, plus manual presets), History States, Async Autosave Interval (`Off`, `1`, `3`, `5` min), Clear Cache, and a live `History + Cache` memory readout. About dialog shows the native stack, live renderer, version and locale line. |
| Shipped | Save (`Ctrl+S`) and Save As (`Ctrl+Shift+S`) support `.ptz`, `.png`, `.jpg`/`.jpeg` and `.webp`. Single-layer flat images save in place on `Ctrl+S`; saving a multi-layer document to a flat format shows a flatten confirmation with an optional sibling `.ptz` backup; JPEG Save As always opens a quality dialog, while `Ctrl+S` on a single-layer JPEG opens it only when no quality is saved yet (reusing the stored quality otherwise); saves run asynchronously off the UI thread with a status-bar progress bar and Cancel. |
| Shipped | Export dialog (`Ctrl+Alt+E`) writes the composite as PNG, JPEG or WebP with progress/done feedback and a quality slider for JPEG (WebP export uses the lossless path, so quality is ignored); Quick Export opens the direct save picker and shows a completion toast. |
| Shipped | Async autosave writes dirty documents to the app cache on a configurable timer (`Off`, `1`, `3`, `5` min; default 1 minute), cancels pending work on manual save, and offers startup recovery after an abnormal exit. An archive is skipped when it belongs to the document already open and is no newer than the file on disk; anything uncertain still offers. Discard removes only the archives the prompt listed, and a row whose document is already open says so instead of opening a second copy. |

## Print

| Status | Capability |
| --- | --- |
| Shipped | Print dialog and inspector (`Ctrl+P`): live composited document preview with paper click-drag reposition, `Top`/`Left` offset controls when uncentered, Printer Setup / Color Management / Position and Size sections, `Copies` (`1..=999`), `Scale` (`1..=1000%`, track `10..=400%`), 300 PPI physical `Scale 100%`, Scale to Fit with prior-scale restore, editable margins, and Show Paper White. |
| Shipped | On Windows the printer list and paper sizes come from the system spooler (failed enumeration reports its reason), native `DocumentPropertiesW` (`Print Settings...`) runs off the UI thread, and async printing sends the composite through GDI with `Preparing...` to `Sent to printer` feedback. |
| Partial | Margins are editable in the dialog rather than read from the printer driver's hardware minimum margins. |
| Not implemented | Printing on macOS and Linux returns a typed unsupported-platform error instead of spooling. |

## Shell and input

| Status | Capability |
| --- | --- |
| Shipped | Title bar and eight top-level menus that open at fixed origins, dismiss on outside click, and enable/disable rows from live document state; the canvas and layer context menus follow the same gates. |
| Shipped | Right dock with Properties, Adjustments, Layers and History panels plus the Navigator, filling the window at any size. |
| Partial | The Navigator shows the page thumbnail and the viewport frame inside it, collapses to its header, fits the view from its header button, and carries a zoom row (minus, track, plus, percent) spanning 5 % to 400 %; with no document open the preview shows a no-image state and the row answers nothing. The track has no drag-free keyboard path and the row's range is narrower than the camera's own 1 % to 10000 % (`CAMERA_MIN_ZOOM` and `CAMERA_MAX_ZOOM` in `crates/photrez/src/display/canvas_bridge/camera.rs`); the `View` menu and `Ctrl+=` / `Ctrl+-` step zoom outside it. |
| Shipped | Status bar reads canvas size, zoom percent, active tool, hint, selected layer (including multi-layer count), Shift 45-degree gradient angle sync and frame timing, marks the autosave state with its colour dot beside the words, and opens the dock's History panel from its History trigger (disabled when no image is open; History shows a `"No image open"` empty state). |
| Shipped | Tool option bars reflow against their real width, and the Move, Selection, Brush, Crop, Text, Paint Bucket and Gradient bars open an overflow panel holding the controls they fold away, while Crop's Cancel and Apply stay pinned. The Move bar's transform cells read the selected layer: X, Y and rotation are editable and commit through core history, W and H show its scaled frame, and a locked layer answers no edit. |
| Shipped | The wide crop bar shows advanced controls inline; the narrow layout puts them under More. These controls include straighten angle, quarter-turn buttons, five composition guides (none, thirds, grid, diagonal, golden), and the Modern/Classic interaction selector. |
| Shipped | The right dock's Properties transform rows read the selected layer: X, Y, W, H and R show its frame and commit through core history, Scale shows the percentage that produced that frame, and the link decides whether a size edit moves one axis or both. |
| Shipped | Every track takes the keyboard: the Paint Bucket tolerance, the text stroke, the brush menu's size, hardness and strength, export quality, the three adjustment channels, the print scale and the Properties opacity track answer arrows, Home and End within their own range, each is a tab stop, and any of them focused from the keyboard carries the same inset accent band the option-bar toggles use. |
| Shipped | Every field the app edits is in the tab order and shows the shared inset accent band when the keyboard reaches it: the New Document name and size boxes, the Resize Canvas size fields, the inline layer-rename field, the option bar's brush, text, shape and tolerance rows, the Move bar and selection geometry rows, the Properties transform rows, and the Print dialog's size and copies rows. Keystrokes follow real focus, so a digit typed after Tab lands in the focused row and replaces its seed, and the row the user left keeps the value it typed. |
| Shipped | An open dialog holds the keyboard: Tab cannot walk out to the canvas or the bars behind it, and when the dialog closes focus returns to the element that held it beforehand. Escape closing the dropdown before the dialog was already tested. |
| Partial | Nothing is focused when a dialog opens, so no control shows the focus band until the first Tab. The limit is cosmetic, not blocked: one Space press confirms an open New Document dialog with no prior focus step, and Escape dismisses it, because the dialog's own key context answers both. A dialog's primary action is not a focus target on open. Making it one needs a focus handle for a button, which the toolkit does not expose and which the test harness cannot observe, so the change would ship unverifiable. |
| Partial | The Move bar's W and H fields show the selected layer's scaled frame and take no typed size. A typed size belongs to the Properties panel's transform rows, which commit through core history. |
| Shipped | The tab strip's Export menu offers Quick Export (direct save picker for PNG, JPEG or WebP) alongside the Export dialog (`Ctrl+Alt+E`). The tab strip and `View` menu toggle the right dock between Side-by-Side and Stacked layouts. |
| Shipped | Global canvas shortcut routing with strict focus isolation across panels, sliders, numeric fields and modals, macOS `Cmd` primary shortcut normalization, and layer shortcuts (`0`-`9` quick opacity, `Ctrl+]`/`[` reorder, `Ctrl+Shift+]`/`[` top/above-Background, `Ctrl+G`/`Ctrl+Shift+G` flip). |
| Shipped | Document tabs: create from the strip's plus button or the File menu, switch, reorder, and close through a Save/Discard/Cancel prompt when dirty; dropping an image onto the tab bar opens it in a new tab. |
| Shipped | Tooltips cover controls, including every tool-rail button and the foreground colour swatch. Native custom cursors (Eyedropper, Paint Bucket, Move, Clone, Gradient, dual-tone `Space` pan hands, and 16-angle rotate) run through GPUI hit-testing on Windows, macOS, and Linux (Windows verified; macOS and Linux live visual checks pending physical hardware). Dynamic Brush and Eraser rings render on the layered popup on Windows and the painted ring path on macOS and Linux. A toast host shows severity border colors for warnings and refusals. |
| Shipped | The window reopens at the remembered position, size and maximized state; a record that no longer lands on a connected display falls back to the centered default. |
| Shipped | Image files dropped onto the window open as documents. |
| Not implemented | A screen-reader accessibility tree: the current GPUI runtime exposes no platform accessibility provider. |

## Automation

| Status | Capability |
| --- | --- |
| Shipped | `photrez-agent` inspects and edits `.ptz` files and renders PNGs without starting the editor. CLI and MCP call one shared operation core. File access is limited to approved roots, and a non-destructive write never replaces an existing destination. The opt-in `overwrite_file` command can replace a destination when `--allow-destructive` and a valid confirmation token are supplied; it quarantines the original before publishing replacement bytes at the same path. Saves recheck at publication time that the destination directory still resolves beneath an approved root, and refuse before writing there if it was moved out mid-save. MCP serves a deterministic tool list over stdio, discoverable with `tools/list`; destructive tools appear only with `--allow-destructive`. The list includes text strokes, decorations, gradient paint and advanced crop. |
| Shipped | Live editor control is opt-in. The editor writes a handshake file only for a launched session, and the agent presents a session id and token. Read consent allows state inspection; write consent allows broad live edits to the active document, including layer visibility changes, history steps, crop, rasterize, and layer transforms that can discard pixels. Every write carries the version last read from the open document. Live edits do not directly write the source `.ptz` file, but they can dirty the document and cause the editor to write it to an autosave cache. |
| Shipped | `ui-snapshot` is a read-only view of the live editor. It lists accessibility controls and focus, reports enablement and a short reason for `set-layer-visibility`, `undo` and `redo`, and names the active document and layer. It needs a live session, a valid token, read consent and an active accessibility tree. With no document open the snapshot still succeeds and marks all three commands unavailable. Control bounds stay `null` because the debug accessibility tree does not carry rectangles. |

## Internationalization

| Status | Capability |
| --- | --- |
| Shipped | 15 shipped UI locales: English (`en`), Indonesian (`id`), 7 international locales (`de`, `es`, `fr`, `ja`, `ko`, `pt-BR`, `zh-CN`), and 6 Indonesian regional locales (`ban`, `bjn`, `jv`, `min`, `nij`, `su`), with CJK font fallbacks (`zh-CN`, `ja`, `ko`). The language choice persists in settings and startup detects the OS locale. |
| Shipped | Key-set parity across all 15 catalogs is enforced by a test, so a key cannot exist in one locale and not the others. Deliberately-untranslated literals (such as axis labels, units and format abbreviations) carry an explicit exemption reason, and the pre-commit guard rejects new hardcoded UI strings in the view and component trees. |

## Packaging

| Status | Capability |
| --- | --- |
| Shipped | Tag-triggered and dry-run-capable release workflow (`.github/workflows/release.yml` + `packaging/`) builds and verifies native installers and portable archives across all three platforms: Windows (`Photrez-0.2.1-x64-setup.exe` per-user NSIS installer into `%LOCALAPPDATA%\Programs\Photrez` with `.ptz` association and *Open with* registration, plus `Photrez-0.2.1-windows-x64-portable.zip`), macOS (`Photrez-0.2.1-macos-arm64.dmg` with ad-hoc signed `Photrez.app`, UTType declarations and `Application::on_open_urls` Finder open support, plus `Photrez-0.2.1-macos-arm64-portable.tar.gz`), and Linux (`Photrez-0.2.1-linux-amd64.deb`, `Photrez-0.2.1-linux-x86_64.rpm`, `Photrez-0.2.1-linux-x86_64.AppImage`, and `Photrez-0.2.1-linux-x64-portable.tar.xz` with freedesktop desktop/MIME/icon entries), each bundling `LICENSE`, `NOTICE` and `THIRD_PARTY.md`, with `SHA256SUMS` and SLSA GitHub Build Provenance attestation. |
| Shipped | Dev loop commands: `cargo xtask dev` (Windows GNU PATH wrapper), `cargo xtask dev-ui`, and the `bacon` check loop with `bacon dev` / `bacon dev-ui`, as documented in `README.md`. |
| Not implemented | Code-signed / notarized installers and an auto-updater; releases are unsigned (ad-hoc signed on macOS) and verified via `SHA256SUMS` and GitHub Build Provenance. |
