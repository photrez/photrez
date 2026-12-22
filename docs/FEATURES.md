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
| Shipped | The native window renders the document composited by `photrez-core` through one display pass, with the transparent checkerboard behind the page. |
| Shipped | Open and save layered `.ptz` projects carrying raster, shape and text layers. The writer emits `version: 3`. Opening a project reads the header version and accepts 1 through 3, so a file from the earliest release opens and is written back at the current version. A missing number or one outside that range is refused as an invalid or unsupported document version. |
| Shipped | Import PNG, JPEG, WebP and BMP images, with dimensions and memory checked against the 16384 px / 1 GiB product bounds before decoding. |
| Shipped | Pan and zoom the camera: wheel zoom anchored at the pointer, Space and middle-drag pan, Fit to Screen (`Ctrl+0`), Actual Size (`Ctrl+1`), `Ctrl+=`/`Ctrl+-`. |
| Shipped | Multiple documents in a tab strip; each tab keeps its own camera; closing the last document shows the welcome card with quick presets. |
| Shipped | Moving a raster layer shows a full-resolution, region-composited live preview while dragging. |
| Not implemented | Adjustment layers and group layers: the production loader refuses them with a typed error; per-layer Basic Adjustments on raster layers are available. |
| Not implemented | PSD import/export. |

## Tools

| Status | Capability |
| --- | --- |
| Shipped | Ten-tool rail: Move (`V`), Selection (`M`), Crop (`C`), Eyedropper (`I`), Brush (`B`), Eraser (`E`), Paint Bucket (`G`), Gradient (`Shift+G`), Shape (`U`), Text (`T`), with an option bar for the active tool. |
| Shipped | Brush and eraser with separate size/hardness/strength plus flow and smoothing, six presets, a calibrated soft-edge profile, `[`/`]` size steps, Shift+`[`/`]` hardness steps, Shift-click straight lines, Shift-drag axis lock, Alt-hold colour sampling, and a right-click brush menu over the canvas. A 20% alpha size ring follows the pointer and keeps a centre crosshair for the brush. On Windows the ring is a separate click-through layered window, so moving it does not repaint the shell and the system pointer is hidden; other platforms paint the ring and hide the system pointer, and very large rings use the painted ring. On the Background layer the eraser paints the background swatch instead of erasing to transparent. |
| Shipped | Paint Bucket with tolerance, contiguous toggle and selection-aware fill; Gradient with linear/radial types, presets, reverse, and a live distance/angle overlay during the drag. |
| Shipped | Shape tool with ten kinds (rectangle, ellipse, line, triangle, star, block arrow, heart, diamond, speech bubble, hexagon) kept parametric, with fill and stroke popovers for colour and width. A shape layer saved with a linear or radial gradient fill renders from that definition (closed shapes; a Line renders its stroke instead); the popover edits solid colour only. |
| Shipped | Eyedropper samples the composited canvas and shows the hex value, with an optional auto-copy preference. |
| Partial | Crop with a Modern mode that tracks picture offset in screen pixels and renders nonzero offset and straighten rotation through a derived viewport raster; preview rebuilding is asynchronous. The bar supports handle resize, frame move, ratio presets and locking, Size mode at a 300 PPI base, delete-cropped-pixels and fill-background options, straighten and quarter-turn controls, five composition guides, arrow-key nudge and per-crop undo. Apply, Enter, the bar button and double-click share one region resolver; Classic mode moves the frame over a still picture. Gaps: low-zoom memory qualification, remaining lifecycle cases, snap and rotation ring, rotated Classic frame, hidden preview, and rendered shield or handle styling. |

## Layers and history

| Status | Capability |
| --- | --- |
| Shipped | Layers panel: add, delete, inline rename (double-click the name or `F2`; Enter or an outside click commits, Escape cancels), duplicate, merge down, merge selected, flatten, stamp visible, reorder, visibility eye on the row's leading edge, lock toggle, opacity, blend mode and live row thumbnails. New layers are numbered like Photoshop (`Layer 1`, `Layer 2`); duplicates use the copy suffix (`Layer 1 copy`). Merge down keeps the lower layer's name; merge selected keeps the topmost selected name. A dragged row carries a compact pill with its thumbnail or `T` badge and a multi-selection count, and the drop paints one accent insertion edge on the valid side. |
| Shipped | Twelve blend modes (normal, multiply, screen, overlay, darken, lighten, colour dodge/burn, soft/hard light, difference, exclusion) composite identically on screen, save, print and export. |
| Shipped | Multi-layer selection by Ctrl-toggle and Shift-range in the panel or by marquee drag on empty canvas; batch delete/duplicate/merge and simultaneous canvas drag. |
| Shipped | Background-layer rules: pinned to the bottom, position/rotation locked, delete refused, renaming converts it to a normal layer. |
| Shipped | Undo/redo (`Ctrl+Z` / `Ctrl+Y` / `Ctrl+Shift+Z`) executed by the core history, one entry per stroke or drag gesture; the History panel lists labelled rows and jumps to any point. |
| Shipped | Per-layer Basic Adjustments (brightness, contrast, saturation) whose sliders commit one history entry per drag through the core command. |
| Shipped | The five undeveloped adjustment groups (Tone Curve, HSL, Color Grading, Detail, Lens Corrections) open and close on their header, each independently, and the opened group shows the dashed In Development card with its description. |

## Selection and transform

| Status | Capability |
| --- | --- |
| Shipped | Rectangular and elliptical marquee with Shift (constrain) and Alt (from center), Select All (`Ctrl+A`), Deselect (`Ctrl+D`), Invert (`Ctrl+Shift+I`), painted as marching ants. |
| Shipped | Selection option bar reads the committed selection and edits X/Y/W/H/angle through core history; a rotate pin turns the selection with Shift snapping to 15 degrees; `Ctrl+T` toggles the transform chrome. |
| Shipped | Cut/copy/paste/delete pixels of a selection (`Ctrl+X`/`Ctrl+C`/`Ctrl+V`/`Delete`); paste creates a new layer, and a copied selection can be pasted into another document. |
| Shipped | Move-tool layer drag with snapping to layer and canvas edges/centres plus guide lines, Alt to disable, arrow-key nudge (1 px, 10 px with Shift). |
| Shipped | Layer transform frame with eight resize handles, rotation, flip, reset and a distance/size HUD that follows the pointer at fixed screen scale. The frame shows for the selected layer under the Move tool, including at rest and while dragging, and for several layers selected together. |
| Shipped | Opacity-aware hit testing: clicking a transparent corner falls through to the layer beneath; text and shape layers select by their box. |

## Text

| Status | Capability |
| --- | --- |
| Shipped | Text tool (`T`): click starts an empty point-text session; typing is WYSIWYG through the document's own rasterizer; `Ctrl+Enter` commits one core history entry and names the layer from its content; Escape cancels; click-away commits; an empty buffer is discarded. |
| Shipped | Text option bar and Properties typography branch carry a live font-family selector over the system and bundled faces, size, alignment, colour, and a stroke popover (width, colour, outside/center/inside); line height and tracking appear in edit mode. |
| Shipped | Text rendering covers point and area text with fill, stroke, weight, italic, underline and strikethrough; golden PNGs pin the measured cases. |
| Shipped | Text layers persist as re-editable metadata in `.ptz` and stay parametric across document boundaries. |
| Shipped | Rasterize a text layer from its option bar: the rendered bitmap becomes the layer's own pixel content in one history entry, the layer then composites from those pixels, and it is no longer re-editable as text. Text that fails validation, such as a non-finite size, is refused with a typed error and stays a text layer. |

## Colour

| Status | Capability |
| --- | --- |
| Shipped | Foreground/background swatches on the tool rail with swap. |
| Shipped | Colour picker: saturation/value box and hue strip with pointer capture (a drag released outside keeps tracking), six-digit hex entry, Cancel/Escape/outside-click revert and Enter/OK commit. |
| Shipped | The picker targets the right thing by context: the paint foreground/background, the selected text layer's colour in edit mode, or a shape's fill/stroke colour. |

## Dialogs and export

| Status | Capability |
| --- | --- |
| Shipped | One shared dialog shell: titlebar with a real close button, body, actions footer; Escape and the close button run each dialog's own dismissal. |
| Shipped | New Document dialog with category tabs (Paper, Social Media, Web & Video, Photography), a preset grid, and a Name/Width/Height/Unit/Background form; defaults to 1080x1080 white. |
| Shipped | Unit-aware dimension fields (px/in/cm/mm/pt at 96 DPI) shared by New Document and Resize Canvas, with the aspect lock deriving the linked dimension. |
| Shipped | Resize Canvas dialog with unit selects, Keep-proportions lock and maximum-dimension warning. |
| Shipped | Settings dialog chooses the UI language and persists it; About dialog shows the native stack, version and locale line. |
| Shipped | Save (`Ctrl+S`) and Save As (`Ctrl+Shift+S`) write `.ptz` projects; an imported flat image routes Save to Save As. |
| Shipped | Export dialog (`Ctrl+Alt+E`) writes the composite as PNG, JPEG or WebP with a quality slider for lossy formats; WebP export is currently the lossless path (quality is ignored), a documented deviation. |
| Shipped | Autosave writes dirty documents to the app cache on a 60-second timer, and a startup recovery pass offers them again after an abnormal exit. An archive is skipped when it belongs to the document already open and is no newer than the file on disk; anything uncertain still offers. Discard removes only the archives the prompt listed, so a skipped one survives a Discard aimed at another document, and a row whose document is already open says so instead of opening a second copy. |

## Print

| Status | Capability |
| --- | --- |
| Shipped | Print dialog and inspector (`Ctrl+P`): paper preview with dashed page, Printer Setup / Color Management / Position and Size sections, 10-400% scale track and Show Paper White option. |
| Shipped | On Windows the composite is sent through the platform print service to the printer chosen in the dialog, with the copies, orientation and paper size selected there. |
| Partial | The printer list comes from the system spooler, and a failed enumeration is reported with its reason instead of an empty list. Paper sizes come from a built-in table, and margins are typed rather than read from the driver. |
| Not implemented | Printing on macOS and Linux returns a typed unsupported-platform error instead of spooling. |
| Not implemented | Print-properties (device-mode) UI, the selected printer's own paper list, and its hardware minimum margins. |

## Shell and input

| Status | Capability |
| --- | --- |
| Shipped | Title bar and eight top-level menus that open at fixed origins, dismiss on outside click, and enable/disable rows from live document state; the canvas and layer context menus follow the same gates. |
| Shipped | Right dock with Properties, Adjustments, Layers and History panels plus the Navigator, filling the window at any size. |
| Partial | The Navigator shows the page thumbnail and the viewport frame inside it, collapses to its header, fits the view from its header button, and carries a zoom row (minus, track, plus, percent) spanning 5 % to 400 %; with no document open the preview shows a no-image state and the row answers nothing. The track has no drag-free keyboard path and the row's range is narrower than the camera's own 1 % to 10000 % (`CAMERA_MIN_ZOOM` and `CAMERA_MAX_ZOOM` in `crates/photrez/src/display/canvas_bridge/camera.rs`); the `View` menu and `Ctrl+=` / `Ctrl+-` step zoom outside it. |
| Shipped | Status bar reads canvas size, zoom percent, active tool, hint, selected layer and frame timing, marks the autosave state with its colour dot beside the words, and opens the dock's History panel from its History trigger. |
| Shipped | Tool option bars reflow against their real width, and the Move, Selection, Brush, Crop, Text, Paint Bucket and Gradient bars open an overflow panel holding the controls they fold away, while Crop's Cancel and Apply stay pinned. The Move bar's transform cells read the selected layer: X, Y and rotation are editable and commit through core history, W and H show its scaled frame, and a locked layer answers no edit. |
| Shipped | The wide crop bar shows advanced controls inline; the narrow layout puts them under More. These controls include straighten angle, quarter-turn buttons, five composition guides (none, thirds, grid, diagonal, golden), and the Modern/Classic interaction selector. |
| Shipped | The right dock's Properties transform rows read the selected layer: X, Y, W, H and R show its frame and commit through core history, Scale shows the percentage that produced that frame, and the link decides whether a size edit moves one axis or both. |
| Shipped | Every track takes the keyboard: the Paint Bucket tolerance, the text stroke, the brush menu's size, hardness and strength, export quality, the three adjustment channels, the print scale and the Properties opacity track answer arrows, Home and End within their own range, each is a tab stop, and any of them focused from the keyboard carries the same inset accent band the option-bar toggles use. |
| Shipped | Every field the app edits is in the tab order and shows the shared inset accent band when the keyboard reaches it: the New Document name and size boxes, the Resize Canvas size fields, the inline layer-rename field, the option bar's brush, text, shape and tolerance rows, the Move bar and selection geometry rows, the Properties transform rows, and the Print dialog's size and copies rows. Keystrokes follow real focus, so a digit typed after Tab lands in the focused row and replaces its seed, and the row the user left keeps the value it typed. |
| Shipped | An open dialog holds the keyboard: Tab cannot walk out to the canvas or the bars behind it, and when the dialog closes focus returns to the element that held it beforehand. Escape closing the dropdown before the dialog was already tested. |
| Partial | Nothing is focused when a dialog opens, so no control shows the focus band until the first Tab. The limit is cosmetic, not blocked: one Space press confirms an open New Document dialog with no prior focus step, and Escape dismisses it, because the dialog's own key context answers both. A dialog's primary action is not a focus target on open. Making it one needs a focus handle for a button, which the toolkit does not expose and which the test harness cannot observe, so the change would ship unverifiable. |
| Partial | The Move bar's W and H fields show the selected layer's scaled frame and take no typed size. A typed size belongs to the Properties panel's transform rows, which commit through core history. |
| Partial | The tab strip's Export button opens the Export dialog, which takes format, quality and the path before it writes. There is no quick-export menu that writes a PNG, JPG or WebP without the dialog. The tab strip's layout toggle is not mounted here: it would switch the right dock between side-by-side and stacked, this app ships one dock layout, and a painted control that answers no click is worse than an absent one. |
| Shipped | Document tabs: create from the strip's plus button or the File menu, switch, reorder, and close through a Save/Discard/Cancel prompt when dirty; the strip's Export button opens the Export dialog. |
| Shipped | Tooltips on controls, including every tool-rail button and the foreground colour swatch. Each tool shows its shortcut key; the swatch shows its name, which has no key. Also a toast host for warnings such as a locked background layer, a canvas size above the maximum, and a layer drag between documents that a guard refuses. |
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
| Shipped | English, Indonesian, and Banjar catalogs drive the interface; the language choice persists in settings and startup detects the OS locale. |
| Partial | 140 rendered strings in the view and component trees are written as literals beside the catalog, each carrying a written exemption reason, so they stay in English whatever the language choice. Localizing any of them needs a new catalog key in every locale, and the catalog rule below names each new key. |
| Shipped | The `en`, `id`, and `bjn` key sets are held equal by a test, so a key cannot exist in one language and not the other. Deliberately-untranslated literals carry an explicit exemption reason, and the pre-commit guard rejects new hardcoded UI strings in the view and component trees. |
| Not implemented | Languages beyond English, Indonesian, and Banjar. |

## Packaging

| Status | Capability |
| --- | --- |
| Shipped | Tag-triggered release workflow builds Windows, macOS and Linux and attaches `Photrez-<tag>-windows-x64.zip`, `Photrez-<tag>-macos-arm64.tar.gz` and `Photrez-<tag>-linux-x64.tar.gz` (executable plus `LICENSE`, `NOTICE`, `THIRD_PARTY.md`) and a `SHA256SUMS` file to the draft GitHub Release. |
| Shipped | Dev loop commands: `cargo xtask dev` (Windows GNU PATH wrapper), `cargo xtask dev-ui`, and the `bacon` check loop with `bacon dev` / `bacon dev-ui`, as documented in `README.md`. |
| Not implemented | Code-signed installers and an auto-updater; releases are unsigned portable archives verified via `SHA256SUMS`. |
