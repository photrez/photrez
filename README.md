<p align="center">
  <img src="./logo.svg" width="96" height="96" alt="Photrez" />
</p>

<h1 align="center">Photrez</h1>

<p align="center">
  <b>Fast, lightweight image editing that feels familiar.</b><br>
  Layers, selections, text, shapes, print, and export in a clean desktop app — GPU-accelerated on Windows, macOS, and Linux.<br>
  Offline, open source, no account or telemetry.
</p>

<p align="center">
  <a href="https://github.com/photrez/photrez/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/photrez/photrez/ci.yml?branch=main&label=ci&style=flat-square&labelColor=1f1f23"></a>
  <img alt="Release: v0.2.1" src="https://img.shields.io/badge/release-v0.2.1-E15A17?style=flat-square&labelColor=1f1f23">
  <img alt="Written in Rust" src="https://img.shields.io/badge/written%20in-Rust-b7410e?style=flat-square&labelColor=1f1f23">
  <img alt="UI: GPUI" src="https://img.shields.io/badge/ui-GPUI-6b7280?style=flat-square&labelColor=1f1f23">
  <img alt="Windows, macOS and Linux" src="https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-6b7280?style=flat-square&labelColor=1f1f23">
  <a href="https://github.com/photrez/photrez/releases"><img alt="Downloads: 209" src="https://img.shields.io/github/downloads/photrez/photrez/total?style=flat-square&labelColor=1f1f23&label=downloads"></a>
  <a href="LICENSE"><img alt="License: AGPL-3.0-or-later" src="https://img.shields.io/badge/license-AGPL--3.0--or--later-6b7280?style=flat-square&labelColor=1f1f23"></a>
</p>

<p align="center">
  <a href="#install">Install</a> &middot;
  <a href="#features">Features</a> &middot;
  <a href="#screenshots">Screenshots</a> &middot;
  <a href="#supported-formats">Formats</a> &middot;
  <a href="#build-from-source">Build</a> &middot;
  <a href="#documentation">Docs</a> &middot;
  <a href="#license">License</a>
</p>

<p align="center">
  <img src="media/editor.png" alt="The native Photrez editor with a layered poster open: the Title text layer selected, Typography and Transform rows in Properties, eight named layers, and the Navigator" width="100%">
  <br>
  <sub>A layered document in the native GPUI application. Typography and Transform read the selected layer; the Layers list and Navigator stay in sync.</sub>
</p>

## What this is

Photrez is a fast, local-first desktop image editor built for everyday layered work. It starts quickly, keeps memory use bounded with sparse 256 px copy-on-write tiles and lazy mipmaps, and renders with GPU viewport acceleration on Windows (Direct3D 11), macOS (Metal), and Linux (`wgpu` Vulkan and OpenGL/GLES 3.0), each guarded by a startup self-test, crash sentinel, and automatic CPU fallback.

It opens layered `.ptz` projects and common raster images (PNG, JPEG, WebP, BMP), saves `.ptz` projects or flat images, exports PNG, JPEG, or WebP files, and ships in 15 UI languages. Under the hood, GPUI draws the desktop interface and `photrez-core` owns the document, pixels, and history in one native Rust process.

## Features

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>Fast, lightweight canvas</h3>
      <p>Sparse 256 px copy-on-write tiles and lazy mipmaps keep memory bounded while staying responsive on layered documents.</p>
      <p>Windows (Direct3D 11), macOS (Metal), and Linux (<code>wgpu</code> Vulkan / OpenGL ES 3.0) default to <code>Auto (GPU)</code> with a startup self-test, crash sentinel, automatic CPU fallback, and a live <code>CPU Only</code> toggle.</p>
    </td>
    <td width="50%" valign="top">
      <h3>Layers and history</h3>
      <p>Add, delete, rename, duplicate, merge, flatten, stamp and reorder layers. Set opacity, visibility, locks (including lock transparency), Basic Adjustments and 12 blend modes with live row thumbnails.</p>
      <p>Undo and redo run through the core history. The History panel lists labelled steps and jumps to any point.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>Selections and transforms</h3>
      <p>Rectangle and ellipse marquees, Select All, Deselect, Invert, cut, copy, paste and delete pixels. Paste creates a layer, and a copied selection can move to another document.</p>
      <p>Move drags, scales and rotates layers with snapping and guides. Crop supports Modern and Classic modes, destructive bake, straighten and composition guides; whole-canvas Rotate and Flip run in one undo step.</p>
    </td>
    <td width="50%" valign="top">
      <h3>Paint, text and shapes</h3>
      <p>Brush and eraser with size, hardness, strength, flow, smoothing, live tip preview menu and paint confirmation prompts. Paint Bucket, linear/radial Gradient, and click-and-drag Eyedropper.</p>
      <p>Re-editable text layers with a searchable font picker and 9 CSS weights. Ten parametric shape kinds (11 presets including directional Arrow) with solid, gradient or no fill and stroke controls.</p>
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>Print, save and export</h3>
      <p>Multi-format Save and Save As (<code>.ptz</code>, PNG, JPEG, WebP) with optional sibling <code>.ptz</code> backup when flattening, plus Quick Export and an Export dialog (WebP export is lossless).</p>
      <p>Print offers a live composited preview with drag reposition, editable margins, scale up to 1000% and native Windows printer properties.</p>
    </td>
    <td width="50%" valign="top">
      <h3>Local and multilingual</h3>
      <p>15 UI languages with CJK font fallbacks. Settings stay in the user profile; configurable async autosave (<code>Off</code>, <code>1</code>, <code>3</code>, <code>5</code> min) offers recovery after an abnormal exit. No cloud account, telemetry or subscription.</p>
      <p><code>Settings -> Performance</code> exposes renderer selection, Smart Auto Memory Limit, history depth and Clear Cache.</p>
    </td>
  </tr>
</table>

## Screenshots

<p align="center">
  <img src="media/brush.gif" alt="Painting an orange brush stroke around the title in the native editor; the Sketch layer thumbnail updates as the stroke lands" width="100%">
  <br>
  <sub>Brush strokes paint on the selected raster layer, and the Layers thumbnail follows the stroke.</sub>
</p>

<p align="center">
  <img src="media/native-start.png" alt="The native Photrez window at startup: the Open Image and New Document actions, four quick presets, Properties, Layers and History panels, and the Navigator" width="100%">
  <br>
  <sub>The native GPUI application at startup. Quick presets, panel dock, layer list and Navigator.</sub>
</p>

The screenshots come from the native GPUI build, not from the archived predecessor.

## Install

Native installers and portable archives are published on the [releases page](https://github.com/photrez/photrez/releases):

- **Windows 10/11 (64-bit):** recommended `Photrez-0.2.1-x64-setup.exe` (per-user NSIS installer into `%LOCALAPPDATA%\Programs\Photrez` with Start Menu entry, `.ptz` file association and *Open with* registration, no administrator rights needed), or portable `Photrez-0.2.1-windows-x64-portable.zip`.
- **macOS 12+ (Apple silicon):** recommended `Photrez-0.2.1-macos-arm64.dmg` (drag `Photrez.app` into `Applications`; ad-hoc signed with `.ptz` Finder open support), or portable `Photrez-0.2.1-macos-arm64-portable.tar.gz`.
- **Linux (X11 or Wayland, x64):** recommended `Photrez-0.2.1-linux-amd64.deb` (Debian/Ubuntu), `Photrez-0.2.1-linux-x86_64.rpm` (Fedora/RHEL), `Photrez-0.2.1-linux-x86_64.AppImage` (universal portable), or `Photrez-0.2.1-linux-x64-portable.tar.xz`.

Photrez keeps settings in `%APPDATA%\photrez` and its cache and autosave archives in `%LOCALAPPDATA%\photrez`. On Windows, the installer installs into `%LOCALAPPDATA%\Programs\Photrez` so upgrading over an existing installation safely updates shortcuts and Add/Remove Programs entries without touching `%APPDATA%\photrez` or `%LOCALAPPDATA%\photrez`. Existing `.ptz` project files from `v0.1.0` onward open directly.

Every installer and archive bundles `LICENSE`, `NOTICE` and `THIRD_PARTY.md`. Verify downloaded files with `sha256sum -c SHA256SUMS` or GitHub Build Provenance (`gh attestation verify <file> --repo photrez/photrez`) before running. Windows builds are unsigned and macOS bundles are ad-hoc signed, so SmartScreen or Gatekeeper may ask to confirm on first launch. There is no auto-updater.

## Supported formats

| Format | Extension | Type | Import | Save / Export | Notes |
| --- | --- | --- | --- | --- | --- |
| Photrez project | `.ptz` | Native project | Yes | Yes | Format v3, backward-compatible from v0.1.0. Keeps layer state, shapes and re-editable text. |
| PNG | `.png` | Raster | Yes | Yes | Full RGBA transparency. |
| JPEG | `.jpg`, `.jpeg` | Raster | Yes | Yes | Save and Export take a quality setting. |
| WebP | `.webp` | Raster | Yes | Yes | Uses the lossless path. |
| BMP | `.bmp` | Raster | Yes | No | Import only. |

PSD import and export are not implemented.

## Essential shortcuts

On macOS, primary shortcuts use `Cmd` in place of `Ctrl`.

| Shortcut | Action |
| --- | --- |
| `V` | Move and transform |
| `M`, `Shift+M` | Rectangle or ellipse marquee |
| `C` | Crop |
| `I` | Eyedropper |
| `B`, `E` | Brush or eraser |
| `[`, `]` | Decrease or increase brush/eraser size |
| `G`, `Shift+G` | Paint Bucket or Gradient |
| `U`, `T` | Shape or Text |
| `Space` (hold + drag) | Pan canvas |
| `0`-`9` | Set selected layer opacity (`10%`-`100%`) |
| `Ctrl+S`, `Ctrl+Shift+S` | Save, Save As |
| `Ctrl+Z` | Undo |
| `Ctrl+Y`, `Ctrl+Shift+Z` | Redo |
| `Ctrl+A`, `Ctrl+D`, `Ctrl+Shift+I` | Select all, deselect, invert |
| `Ctrl+T` | Toggle selection transform handles (Selection tool), or switch to Move with transform controls |
| `Ctrl+J`, `Ctrl+E` | Duplicate layer, merge down |
| `Ctrl+X`, `Ctrl+C`, `Ctrl+V`, `Delete` | Cut, copy, paste, delete selection |
| `Ctrl+0`, `Ctrl+1` | Fit to screen, actual size |
| `Ctrl+P` | Print (Windows) |
| `Ctrl+Shift+P` | Toggle the right dock |
| `Ctrl+Alt+E` | Export |

## Build from source

Use the Rust toolchain pinned by `rust-toolchain.toml`. Run `cargo xtask doctor` once on a fresh clone to see the toolchain, linker, and `bacon` status.

```bash
cargo xtask dev                    # Run the app (MinGW PATH fix only on Windows GNU)
cargo xtask dev-ui                 # UI iteration profile, photrez at opt-level 0
cargo xtask watch                  # Rebuild and restart the app on save (hot reload)
bacon                              # Save-triggered cargo check -p photrez
cargo build --release -p photrez   # Release binary at target/release/photrez
```

Workspace tasks (only what plain cargo cannot do on its own):

```bash
cargo xtask dev        # build and run with the GNU linker directory on PATH
cargo xtask dev-ui     # same, dev-ui profile (app crate at opt-level 0)
cargo xtask watch      # rebuild and restart on save through bacon
cargo xtask doctor     # toolchain, bacon and linker probe
cargo xtask ci         # format, clippy and workspace tests
cargo xtask set-version <semver>  # single-source the app version
```

A compiled Rust app cannot reload modules in place, so the hot reload loop is rebuild and restart on save: `bacon dev` (dev profile) or `bacon dev-ui` (UI profile). See `CONTRIBUTING.md` for the full task list and the one-time `cargo install --locked bacon` setup.

Workspace checks:

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p photrez
cargo build -p photrez-agent
```

## Platform notes

| Platform | Status | Print | Notes |
| --- | --- | --- | --- |
| Windows 10/11 (x64) | Supported | Native print dialog, live preview and `Print Settings...` | Primary development platform. Defaults to Direct3D 11 `Auto (GPU)` viewport with automatic CPU fallback and a `CPU Only` toggle in `Settings -> Performance`. |
| macOS 12+ (Apple silicon) | Supported | Typed unsupported-platform error | Defaults to Metal `Auto (GPU)` (guarded by a startup self-test and crash sentinel with automatic CPU fallback and a live `CPU Only` toggle); primary shortcuts bind `Cmd`. |
| Linux (X11 or Wayland, x64) | Supported | Typed unsupported-platform error | Defaults to `wgpu` `Auto (GPU)` (Vulkan and OpenGL/GLES 3.0, guarded by a startup self-test and crash sentinel with automatic CPU fallback and a live `CPU Only` toggle; physical Linux GPU testing is pending). Needs fontconfig, FreeType and a Vulkan or OpenGL driver. |

Installers and portable archives are unsigned (ad-hoc signed on macOS). Verify `SHA256SUMS` or GitHub Build Provenance before running.

## Under the hood

| Crate | Owns |
| --- | --- |
| `crates/photrez` | GPUI shell, canvas display, input policy, views and GUI services |
| `crates/core` | Engine, command dispatch, history, pixel document owner and facade |
| `crates/document` | Persisted content model, layer parameters and resource ids |
| `crates/raster` | Pixel buffers, tiles, copy-on-write state and brush geometry |
| `crates/format` | `.ptz` envelope, reader, writer and image codecs |
| `crates/render` | CPU compositing, shape rasterization and text rasterization |
| `crates/gpu` | Windows Direct3D 11, macOS Metal, and Linux `wgpu` tiled GPU viewport backends, shaders and startup self-test |
| `crates/storage` | Headless document loading and saving, file boundary and archive limits |
| `crates/agent` | Headless document operations, MCP server and live CLI |
| `crates/xtask` | Repository tasks and version reporting |

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the runtime design. The archived predecessor lives in [photrez/photrez-legacy](https://github.com/photrez/photrez-legacy).

## FAQ

<details>
<summary><b>Does Photrez need an internet connection or an account?</b></summary>
<p>No. The editor runs offline. It uses no account, telemetry or cloud service.</p>
</details>

<details>
<summary><b>Does Photrez open PSD files?</b></summary>
<p>No. Layered documents use the native <code>.ptz</code> format. Raster images open as a single layer. PSD is not implemented.</p>
</details>

<details>
<summary><b>What is the difference between Save and Export?</b></summary>
<p><b>Save</b> (<code>Ctrl+S</code>) and <b>Save As</b> (<code>Ctrl+Shift+S</code>) support layered <code>.ptz</code> projects as well as flat PNG, JPEG and WebP files. Pressing <code>Ctrl+S</code> on a single-layer flat image saves in place; saving a multi-layer document to a flat format asks to flatten and offers a sibling <code>.ptz</code> backup. <b>Export</b> (<code>Ctrl+Alt+E</code>) and <b>Quick Export</b> always write a flat copy without changing the document's active path.</p>
</details>

<details>
<summary><b>Is there autosave after a crash?</b></summary>
<p>Yes. While a document is dirty, Photrez writes an async autosave archive to the local cache on a configurable interval (<code>Off</code>, <code>1</code>, <code>3</code> or <code>5</code> minutes in <code>Settings -> Performance</code>; default 1 minute). Manual saves cancel pending autosave work, and the next launch offers recovery for unsaved archives. Everything stays local.</p>
</details>

<details>
<summary><b>What happens when I close a document with unsaved changes?</b></summary>
<p>Photrez asks for a decision: Save, Discard or Cancel. Cancel keeps the document open and dirty. With no unsaved change, the tab closes immediately and the nearest tab becomes active.</p>
</details>

## Automating Photrez from an AI agent

`photrez-agent` exposes a supported set of document operations through MCP over stdio. An agent can build a document, edit layers and render a PNG without starting GPUI. Merge this example at the top level of an OpenCode configuration. If an `mcp.servers` block already exists, add only the `photrez` entry under it:

```json
{
  "mcp": {
    "servers": {
      "photrez": {
        "type": "local",
        "command": [
          "D:/path/to/photrez-agent.exe",
          "mcp",
          "--read-root",
          "D:/photrez/work",
          "--write-root",
          "D:/photrez/work"
        ]
      }
    }
  }
}
```

Replace the binary path and the two directories. The read root is where input documents must live. The write root is where new documents and rendered images go. A path outside either root is refused. Change both roots to a directory your agent may write to. OpenCode reads `mcp.servers` and a `command` array; other clients use their own shape. Claude Desktop, for example, expects `mcpServers` and puts the arguments in a separate `args` array.

A typical thumbnail job uses these tools in order:

1. `create_document` with `document_id`, `name`, `width: 1280`, `height: 720`, and `output_path: "D:/photrez/work/thumbnail-1.ptz"`.
2. `add_text_layer` with `path: "D:/photrez/work/thumbnail-1.ptz"` and a fresh `output_path: "D:/photrez/work/thumbnail-2.ptz"`.
3. `add_shape_layer` with `path: "D:/photrez/work/thumbnail-2.ptz"` and a fresh `output_path: "D:/photrez/work/thumbnail-3.ptz"`.
4. `resize_canvas` or `crop_canvas` if the composition needs a different frame.
5. `render_document` with the final `.ptz` under `D:/photrez/work` and an `output_path` ending in `.png` under the same write root.

Ordinary writes refuse an existing destination, so give each step a new filename.
`inspect_document` reports the dimensions, layer list and selection so an agent
can verify a result before rendering it. A dispatched MCP operation returns its
operation JSON in the tool response content, not as standalone stdout. A request
that fails validation before dispatch, such as `inspect_document` without
`path`, returns a JSON-RPC `invalid_params` error with no tool response content,
so read `error` for that case.

For CLI operations, `--json` writes the result as JSON to stdout;
`photrez-agent inspect` and `photrez-agent live` emit JSON by default. Malformed
arguments on a non-MCP CLI invocation that fail parsing before dispatch go
through `fail` and print an `invalid_input` JSON object to stdout even without
`--json`. This pre-dispatch path is separate from a dispatched operation
failure, which writes diagnostics to stderr in plain mode. See
[CONTRIBUTING.md](CONTRIBUTING.md) for the full operation list, resource URIs
and refusal codes.

For control of the document currently open in the editor, launch Photrez with
`PHOTREZ_AGENT_BRIDGE_FILE` set to a handshake path. The path must be inside a
configured read root, for example `D:/photrez/work/handshake.json` under the
`D:/photrez/work` read root, and the MCP server must be started with that root
in `--read-root`. Use a fresh path no editor is using: the editor refuses to
replace an existing handshake file, so remove a stale one only after the
previous editor has exited. The editor writes a session id, token and loopback port there.
Pass that path to the `live_call` MCP tool with a `method` and `params`; it uses
the same consent rules as `photrez-agent live` and adds no listener or file
write. Allow Read and Allow Write close the consent dialog. To revoke a live
grant, use Revoke in the canvas workspace. See [CONTRIBUTING.md](CONTRIBUTING.md)
for the live method list.

## Documentation

- [Documentation index](docs/README.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Feature matrix](docs/FEATURES.md)
- [UI guide](docs/UI_GUIDE.md)
- [Contributing](CONTRIBUTING.md)
- [Security policy](SECURITY.md)
- [Changelog](CHANGELOG.md)
- [Third-party notices](THIRD_PARTY.md)

## License

Photrez is open-source software under the **AGPL-3.0-or-later** licence. See [LICENSE](LICENSE).
