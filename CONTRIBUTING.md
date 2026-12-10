# Contributing to Photrez

Thanks for helping improve Photrez! We welcome contributions that help make Photrez a faster, more reliable desktop image editor for creators.

## Ground Rules

- **Scope:** Align proposals with the current product and keep changes focused.
- **Layout Stability:** Preserve existing desktop UI structures unless a change explicitly requires UI redesign.
- **Architecture:** Respect runtime ownership boundaries described in `docs/ARCHITECTURE.md`.
- **Focused Changes:** Prefer small, well-tested pull requests over large, unannounced refactors.
- **Dependencies:** Avoid adding external dependencies unless strictly necessary.

## Development Setup

### Toolchain

Install the Rust toolchain named by [`rust-toolchain.toml`](rust-toolchain.toml).
It pins the compiler version and the components, so a fresh clone and a CI run
evaluate the same `rustc`, `clippy` and `rustfmt`.

Run `cargo xtask doctor` once on a fresh clone. It prints the `rustc` and
`cargo` versions, the active toolchain host, the linker directory, the
Windows SDK compiler and whether `bacon` is on `PATH`. It writes nothing.

### System packages

GPUI needs the X11, Wayland, fontconfig and Vulkan client libraries. On
Debian or Ubuntu, install them before the first build:

```bash
sudo apt-get update
sudo apt-get install -y libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libx11-dev libfontconfig1-dev libfreetype6-dev \
  libvulkan-dev
```

On macOS, install the Xcode command line tools with `xcode-select --install`.
On Windows, see the toolchain table below.

### Windows toolchains

Windows has two Rust toolchains. Use MSVC: `rustup` installs it by default and
CI builds and tests it. The GNU toolchain builds too, but CI does not cover it.

| Toolchain | What you need | Status |
| --- | --- | --- |
| `x86_64-pc-windows-msvc` | Visual Studio Build Tools with the "Desktop development with C++" workload | Recommended. `rustup` installs this host by default on Windows, and CI builds and tests this toolchain. `cargo xtask dev` needs no extra `PATH` entry. |
| `x86_64-pc-windows-gnu` | MSYS2 with `mingw-w64-x86_64-gcc` | Supported for local work. CI does not run this toolchain. `cargo xtask dev` adds the MinGW directory to the child `PATH`. |

Two Windows-specific notes:

- **Keep one MinGW on `PATH`, MSYS2's first.** Git for Windows ships its own
  `mingw64\bin` with the same MinGW runtime DLL names as MSYS2. When Git's
  directory comes first, `cc1.exe` loads the wrong DLLs and dies silently, so
  `windres` reports only "preprocessing failed". Put `C:\msys64\mingw64\bin`
  before `...\Git\mingw64\bin`, or remove Git's copy. This applies to the GNU
  toolchain only.
- **Release builds need the Windows SDK.** `gpui-fast-windows` compiles HLSL
  shaders with `fxc.exe` from the Windows SDK. A debug build does not need it.
  The SDK ships with Visual Studio and also installs standalone
  (`winget install Microsoft.WindowsSDK.10.0.26100`).

### Build and run

Standard Cargo is the default build tool, and the dev loop does not depend on
a particular Cargo binary. Run these from the repository root:

```bash
cargo build
cargo dev             # Run the app with the dev profile
cargo ui              # UI iteration profile
cargo xtask dev       # Same as cargo dev, with the MinGW directory on PATH on GNU hosts
cargo xtask watch     # Rebuild and restart the app on save
bacon                 # Save-triggered cargo check -p photrez
```

On the GNU toolchain, a build also needs the MinGW directory on `PATH`.
`cargo xtask dev` prepends it to the child process only. Our internal
machines run a separate Cargo build with shared dependencies for faster
rebuilds and disk self-cleaning; contributors do not need it.

### Rebuild and restart on save

A compiled Rust app cannot reload modules in place, so the fast loop is
rebuild and restart on save. The `bacon.toml` file defines it:

```bash
bacon run       # rebuild and restart the app on save (dev profile)
bacon run-ui    # same, dev-ui profile
cargo xtask watch
```

Both `run` jobs set `background = false` and `on_change_strategy =
"kill_then_restart"`, so the app restarts as soon as a save lands. State is
lost on each restart. While `bacon` runs, plain `cargo check`, `cargo test`
and `cargo clippy` stay the source of truth for correctness. Install `bacon`
once with `cargo install --locked bacon`. Plain `bacon` with no argument runs
the default `check` job.

### Workspace tasks

`cargo xtask` is the task crate for this workspace. It needs only `cargo`,
`rustc`, and the repository itself, so it works on a fresh clone with no
extra install. It holds only the tasks plain cargo cannot do on its own:
running the app with the MinGW directory on `PATH` on GNU hosts, watching
rebuilds through `bacon`, probing the environment, bumping the version, and
running the workspace gate as one command.

```bash
cargo xtask dev       # build and run, MinGW directory on child PATH on GNU hosts
cargo xtask dev-ui    # same, dev-ui profile (app crate at opt-level 1)
cargo xtask watch     # rebuild and restart on save through bacon
cargo xtask doctor    # toolchain, bacon and linker probe
cargo xtask ci        # format, clippy, core and workspace tests
cargo xtask set-version <semver>  # single-source the app version
```

The matching aliases in `.cargo/config.toml` are `cargo dev`, `cargo ui`,
`cargo verify` (clippy with warnings denied) and `cargo doctor`. Extra
arguments after `dev` and `dev-ui` are forwarded to the app after `--`.

### Headless agent operations

`photrez-agent` inspects and edits `.ptz` documents and renders PNGs without
starting the editor. It accesses files only inside the directories you pass as
roots. A path is not usable merely because it exists.

Ordinary document edits and rendering require an input `.ptz` and a new
destination. They refuse an existing destination and never modify the source.
`create-document` needs no input file. `overwrite-file` and `delete-file` are
exceptions that require confirmation: with `--allow-destructive` and a
single-use token from `prepare-destructive`, `overwrite-file` replaces the
target and `delete-file` moves it into `.photrez-quarantine` in the write root.

```bash
cargo run -p photrez-agent -- inspect \
  --read-root <dir> --json <file.ptz>
cargo run -p photrez-agent -- set-layer-visibility \
  --read-root <dir> --write-root <dir> \
  --layer <layer-id> --visible false --json <input.ptz> <new-output.ptz>
cargo run -p photrez-agent -- render \
  --read-root <dir> --write-root <dir> --json <input.ptz> <new-output.png>
```

Use MCP `tools/list` to discover the enabled operations. It also includes
`live_call`; destructive tools are omitted unless the server starts with
`--allow-destructive`. Ordinary write operations take an input `.ptz` and a new
output path; `create-document` takes no input. CLI names are kebab-case; MCP
tool names use the same names in snake_case.

Four operations are destructive and disabled by default. Start the process with
`--allow-destructive` to expose them. `prepare-destructive` previews the
canonical path and returns a single-use confirmation token bound to one
operation and one path. `delete-file` and `overwrite-file` consume that token
before touching anything. `restore-quarantine` undoes a delete or overwrite.
Before a mutation, the old file moves into `.photrez-quarantine` inside the
write root together with metadata naming its original path. A staging failure
before the move leaves the original untouched. If the directory sync fails
after the move, staging returns `recovery_failed` with an `entry_id`, and the
original is already in quarantine: keep that id and call `restore-quarantine`
after the storage error is resolved. Existing outputs are still refused
without this opt-in.

`delete-file` and `overwrite-file` return an `entry_id` when they commit. Keep
that id. `restore-quarantine` needs it, and no operation lists pending
recoveries. The staged bytes and metadata live in
`.photrez-quarantine/<entry_id>.bin` and `.photrez-quarantine/<entry_id>.json`
within the write root. A failed restore returns the same `entry_id` and a
`next_action` that names this quarantine metadata. An `output_exists` refusal
means the original path is occupied. Move the occupying file to a safe location
before calling `restore-quarantine` again. The primary restore path never
overwrites that path; the fallback needs exclusive access (see below).

The token directory `.photrez-tokens` and the quarantine directory are private
to the account running the agent. Before a record is read or written, the agent
requires the write root and the directory to be owned by the account running it,
opens the directory as a directory without following a symlink in its final
component, and removes inherited access. The directory-only open refuses a FIFO
or other non-directory entry instead of waiting on it. The checked handle is
reused for token and recovery I/O, so a second name lookup cannot resolve
another directory. A quarantine handle is shared by the records under one write
root, and the reserved name is re-checked before each stage, so a renamed
directory cannot absorb later records. The reserved name must not change while
a stage is in progress. A record that another principal owns is not
accepted. On
Windows the account comes from the process access token, so a launcher cannot
change it through the process security descriptor. A write root owned by another
principal cannot provide this guarantee, and destructive operations fail there
instead of trusting a substituted record. Before a delete or overwrite stages a
file, the agent also checks that the same file can be hard-linked in its own
directory, so a per-file hard-link policy and a denied add right are caught
while the original is still in place. Restore links from quarantine into that
directory. A policy or LSM rule that allows only one direction can still leave
the file in quarantine for manual recovery, and volumes that report hard links
as unsupported keep the rename fallback.

Known limits of quarantine recovery: the primary publication uses an atomic
no-replace hard link, but on volumes without hard links the fallback renames
after a separate occupancy check, so a concurrent writer can still lose a file
at the destination. That fallback needs exclusive access to the destination:
the check cannot stop another writer from creating the name in between. The
recovery id is returned only after the move, so an interrupted overwrite can
leave the target absent, and a lost reply can hide whether the overwrite
published. A restore can also report success while a staged link survives a
cleanup failure, and a retry then reports the same occupancy conflict as for
another writer's file. Publication syncs the destination entry through the
retained write-root handle before it removes the source link, so a failed sync
keeps the staged file and the recovery record. An overwrite whose link exists
but whose sync fails returns `published` with the target and entry id instead
of a failed write. The rename fallback flushes its destination entry too; a
lost flush keeps the record and returns `restored_not_durable` with the file
already at its original path. Removing that record, and removing a staged link
that survived publication, are not synced: a crash can leave a stale record
behind. On non-Unix systems the directory-sync step is a no-op, and Unix
staging reopens directories by pathname to flush them.

| CLI subcommand | MCP tool | Effect |
| --- | --- | --- |
| `create-document` | `create_document` | Create an empty .ptz with a chosen id, name, and dimensions, without an input file |
| `inspect` | `inspect_document` | Read layers, dimensions, selection, visibility |
| `save` | `save_document` | Copy a document to a new path |
| `set-layer-visibility` | `set_layer_visibility` | Set one layer's visibility |
| `set-layer-opacity` | `set_layer_opacity` | Set one layer's opacity (0 to 1) |
| `rename-layer` | `rename_layer` | Rename a layer |
| `reorder-layer` | `reorder_layer` | Move a layer to a stack index |
| `set-layer-locked` | `set_layer_locked` | Set base, transparency, position, or rotation lock |
| `set-layer-blend-mode` | `set_layer_blend_mode` | Set one of twelve blend modes |
| `set-background-flag` | `set_background_flag` | Mark a layer as Background |
| `delete-layer` | `delete_layer` | Delete a layer |
| `add-layer` | `add_layer` | Add a transparent raster layer |
| `add-text-layer` | `add_text_layer` | Add a text layer with content, font, size, and colour |
| `add-shape-layer` | `add_shape_layer` | Add a parametric shape layer with fill and stroke; `fill_gradient` writes a linear or radial gradient fill |
| `add-image-layer` | `add_image_layer` | Add a decoded PNG, JPEG, WebP or BMP as a raster layer |
| `paint-gradient` | `paint_gradient` | Paint a linear or radial gradient as a raster layer |
| `transform-layer` | `transform_layer` | Set position, scale, rotation, and flips |
| `set-layer-adjustment` | `set_layer_adjustment` | Set brightness, contrast, saturation |
| `clear-layer-adjustment` | `clear_layer_adjustment` | Remove a layer's adjustment |
| `resize-canvas` | `resize_canvas` | Change canvas size without moving layers |
| `crop-canvas` | `crop_canvas` | Crop the canvas and offset unlocked layers |
| `select-all` | `select_all` | Select the whole canvas |
| `clear-selection` | `clear_selection` | Clear the selection |
| `set-selection` | `set_selection` | Set a rectangular selection |
| `set-layers-visibility` | `set_layers_visibility` | Batch visibility in one history entry |
| `set-layers-opacity` | `set_layers_opacity` | Batch opacity in one history entry |
| `set-layers-locked` | `set_layers_locked` | Batch base lock in one history entry |
| `set-layers-blend-mode` | `set_layers_blend_mode` | Batch blend mode in one history entry |
| `duplicate-layer` | `duplicate_layer` | Duplicate a layer with its pixels |
| `merge-down` | `merge_down` | Merge a layer into the one below it |
| `merge-selected` | `merge_selected` | Merge several layers into one raster |
| `flatten` | `flatten` | Flatten all layers into one Background |
| `rasterize-layer` | `rasterize_layer` | Rasterize a shape or text layer |
| `apply-basic-adjustment` | `apply_basic_adjustment` | Bake adjustment metadata into pixels |
| `apply-crop` | `apply_crop` | Crop destructively; discarding outside pixels is the default; pass `--delete_cropped_pixels false` to retain them |
| `render` | `render_document` | Render document pixels to a new PNG |
| `duplicate-layers` | `duplicate_layers` | Duplicate several layers with their pixels in one history entry; pass `--layer` and `--new-layer-id` once per pair |
| `delete-layers` | `delete_layers` | Delete several layers in one history entry; pass `--layer` once per id |
| `invert-selection` | `invert_selection` | Invert the selection, or select the whole canvas when none is set |

Run `photrez-agent --help` or `photrez-agent <operation> --help` for the full
flag list, and `--version` for the build version.

`--read-root` and `--write-root` can be repeated. A write command needs a write
root. To render a file that a previous command wrote, pass its directory as a
read root too.

Without `--json`, a successful command writes a short line to stdout. A failed
operation exits nonzero, writes diagnostics to stderr, and writes no JSON to
stdout. Invalid input is different: the parser's `fail` writes an `invalid_input`
JSON object to stdout even without `--json`. With `--json`, stdout holds one
JSON object, and a failed operation exits nonzero and still writes that object.
The envelope depends on the command family:

- Headless document edits and `inspect` use a flat object with `operation`,
  `ok`, `changed`, `document_id`, `changes`, `document_version`, `output_path`,
  and `error`.
- A successful `live` command wraps the bridge result in a nested object,
  `{"ok": true, "result": {...}}`. A mutation reply carries `changed` and
  `document_version`. An undo or redo reply carries `changed` but omits
  `document_version`; read `state` for a fresh binding after a history step.
  Only `state` carries `session_generation`; read that field from `state`, not
  from a mutation reply.
- A successful destructive command also uses a nested `result`. For
  `delete-file --json`, `result.entry_id` is the quarantine recovery id that
  `restore_quarantine` needs.

`inspect` and `live` use JSON mode by default, without `--json`. Error codes
are `invalid_input`, `unknown_layer`, `path_outside_root`, `output_exists`,
`resource_limit`, `write_failed`, `published`, and `internal`. Each error carries
a `next_action`. `published` means the destination is already visible and only
the durability step failed; the message names the output path, so do not retry
as if nothing was written. `document_version` is the process-local engine
counter, not the PTZ format version.

The same binary is an MCP stdio server. Register it with your client as a
command plus arguments:

```json
{
  "mcpServers": {
    "photrez": {
      "command": "photrez-agent",
      "args": ["mcp", "--read-root", "<dir>", "--write-root", "<dir>"]
    }
  }
}
```

Use `tools/list` to discover the enabled MCP tools. It includes `live_call` and
omits destructive tools unless the server starts with `--allow-destructive`.
The server advertises support for MCP `2026-07-28`. stdout carries protocol
messages only, so diagnostics go to stderr. Two failure shapes exist. Missing
or invalid arguments are rejected before dispatch: `operation_from_fields`
fails and the server returns a JSON-RPC `invalid_params` error, not a tool
result. A dispatched operation that fails returns a tool result with
`isError: true` and the same JSON body as text. Clients must handle both shapes.

Each tool carries discovery annotations. `inspect_document` is read-only;
operations that discard or overwrite pixels are marked destructive; `set_*`
and `clear_*` operations are marked idempotent because an unchanged value
returns `changed: false`. All tools are closed-world.

A live session is also reachable from MCP. The opt-in editor writes a handshake
file; pass its path and a live method to the `live_call` tool:

```bash
photrez-agent mcp --read-root <handshake-dir>   # handshake named by live_call
```

`live_call` uses the same loopback bridge and consent rules as `photrez-agent
live`. It adds no listener, transport, or file write. A refusal from the bridge
returns `isError: true` with the same JSON body, and a missing or malformed
handshake is an MCP invalid-params error.

The server also exposes four read-only resources. `photrez://documents` lists
`.ptz` files under the read roots. `photrez://commands` is the command catalog
with field types. `photrez://capabilities` reports the supported MCP protocol
version, the base write policy, and the token-bound `overwrite-file` exception
when `--allow-destructive` is enabled. It also reports live session support and
the live method list. `photrez://roots` lists the configured roots. Each read
returns JSON text. An unknown URI returns JSON-RPC `-32602`; an empty `contents`
list is never used to signal a missing resource.

### Live access

An agent can also work on the document currently open in Photrez. This is
opt-in. A live session starts only when the editor is launched for that purpose;
the editor then writes a short-lived handshake file containing a session id, a
random token, and a loopback port. No bridge listens without that launch.

Set `PHOTREZ_AGENT_BRIDGE_FILE` to a path no editor is using. The editor creates
that file exclusively and does not start the bridge when the path already
exists. Use a fresh path for each launch. Remove a stale handshake only after
the previous editor has exited; never replace a file that an active session
uses.

The editor presents a consent dialog. Read access allows state inspection only.
Write access is a separate grant and allows layer visibility, opacity, name,
lock, blend mode, stack order, transform and adjustment changes, selection
changes, pixel baking, canvas resize and crop, viewport zoom and fit, and
history steps. Viewport mutations (`set-zoom` and `fit-to-screen`) need write
consent, `--document-id`, `--session-generation`, and `--expected-version`,
like other view-state writes. `viewport-state` is a read-only query.
Allow Read and Allow Write close the consent dialog. To revoke a live grant,
use Revoke in the canvas workspace.
Live edits never write a `.ptz` file and never overwrite an existing file.
The loopback listener accepts one connection at a time, before and after
authentication. Frame ceilings and read deadlines bound each read, so a local
process that holds the connection delays other local callers but does not gain
document access. `state` also composites eligible canvases for its render
response, even when the caller only needs identity and version.

```bash
photrez-agent live --handshake <file> --method state
# Read document_id, document_version and session_generation from the state
# result. Use them as <id>, <n> and <g> in every write or history command below.
# state is the authoritative source for all three: a mutation reply may omit
# session_generation. After each successful edit or a conflict, read state again
# and refresh all three values before the next write.
photrez-agent live --handshake <file> --method set-layer-visibility \
  --layer <layer-id> --visible false --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method undo \
  --document-id <id> --expected-version <n> --session-generation <g>
photrez-agent live --handshake <file> --method redo \
  --document-id <id> --expected-version <n> --session-generation <g>
photrez-agent live --handshake <file> --method set-layer-opacity \
  --layer <layer-id> --opacity <0-1> --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method rename-layer \
  --layer <layer-id> --name <text> --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method set-layer-locked \
  --layer <layer-id> --locked true --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method set-layer-blend-mode \
  --layer <layer-id> --mode <mode> --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method reorder-layer \
  --layer <layer-id> --to <index> --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method transform-layer \
  --layer <layer-id> --x <n> --y <n> --scale-x <n> --scale-y <n> \
  --rotation <radians> --flip-h true --flip-v false \
  --document-id <id> --expected-version <n> --session-generation <g>
photrez-agent live --handshake <file> --method set-layer-adjustment \
  --layer <layer-id> --brightness <n> --contrast <n> --saturation <n> \
  --document-id <id> --expected-version <n> --session-generation <g>
photrez-agent live --handshake <file> --method clear-layer-adjustment \
  --layer <layer-id> --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method rasterize-layer \
  --layer <layer-id> --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method resize-canvas \
  --width <n> --height <n> --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method crop-canvas \
  --x <n> --y <n> --width <n> --height <n> --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method apply-crop \
  --x <n> --y <n> --width <n> --height <n> --document-id <id> --expected-version <n> \
  --session-generation <g>
photrez-agent live --handshake <file> --method select-all \
  --document-id <id> --expected-version <n> --session-generation <g>
photrez-agent live --handshake <file> --method clear-selection \
  --document-id <id> --expected-version <n> --session-generation <g>
photrez-agent live --handshake <file> --method set-selection \
  --x <n> --y <n> --width <n> --height <n> --angle <radians> \
  --document-id <id> --expected-version <n> --session-generation <g>
photrez-agent live --handshake <file> --method invert-selection \
  --document-id <id> --expected-version <n> --session-generation <g>
photrez-agent live --handshake <file> --method set-zoom --zoom <n> \
  --document-id <id> --expected-version <n> --session-generation <g>
photrez-agent live --handshake <file> --method fit-to-screen \
  --document-id <id> --expected-version <n> --session-generation <g>
# Read-only and view-state calls take none of these binding arguments.
photrez-agent live --handshake <file> --method viewport-state
photrez-agent live --handshake <file> --method ui-snapshot
```

The live CLI takes `--rotation` and `--angle` in radians and converts them to the
document's degrees. The headless tool schema documents the same fields in
degrees, because the headless adapter stores the value directly.

`ui-snapshot` is read-only. It lists accessibility controls with their roles,
labels, and enabled state, the current focus, and command enablement. A
control's `enabled` is `true`, `false`, or `null`. `null` means the captured
node has no Boolean `aria.disabled`, so the state is unknown; it does not mean
the control is disabled. Each
entry in `command_enablement` has an `available` flag and a `reason` that is
`null` when the command can run. `available_commands` lists the names that can
run now. `unavailable_commands` lists each blocked name with a stable reason.
`active_document_id` and `active_layer_id` name the current targets, or `null`
when none is open. Undo and redo use the editor's own enablement checks. Layer
visibility needs write consent and a selected layer. With no document open,
`available_commands` is empty and `unavailable_commands` holds 22 entries. Each
entry has the reason `No document is open`, and the snapshot still returns
`ok: true`. It requires an assistive technology
client attached to the editor; otherwise it returns `ui_unavailable`. Debug
accessibility trees do not carry rectangle bounds, so the `bounds` field is
`null` and `bounds_available` is `false`.

Every write or history step requires the document id, version, and session
generation last read from `state`. Read `state` again after a successful edit or
a conflict to refresh all three values. Every `state` read advances the
bridge-wide generation, so another authorized inspection can invalidate a
prepared write without a document change. Read-only and view-state calls take none
of these arguments. A stale version is refused with `version_conflict`; a
request bound to another document or an earlier session is refused with
`document_conflict`. Other refusals are `no_document`, `session_unknown`,
`token_rejected`, `consent_required`, and `consent_expired`. The bridge waits at
most 30 seconds for the editor to answer one request; a stalled frame returns
`request_timeout` instead of blocking the next caller. The bundled
`photrez-agent` client waits at most 5 seconds for that live reply, so it can
report `unknown_outcome` before the bridge's own bound expires. For a write, a timeout
still has an unknown outcome: the editor can apply the queued edit after the
wait ends, so read `state` before retrying.
Closing the editor or revoking consent stops the bridge and cancels any request
in flight.

A write can return `unknown_outcome` with `write_may_have_applied: true`. This
result means the reply was lost after the write was sent. The editor may still
apply the write after the reply. Read `state` and check the editor before you
retry. Do not treat `unknown_outcome` as proof that the edit was refused.

### Checks

Before opening a pull request, run the local workspace gates:

```bash
cargo xtask ci        # format, clippy, core and workspace tests
cargo build -p photrez
cargo build -p photrez-agent
```

The build commands link the shipped executable and the headless agent:
the workspace tests only build test harnesses, so both binaries are linked
here.

`cargo test -p photrez --test agent` drives the `photrez-agent` binary for its
live bridge tests, so run `cargo build -p photrez-agent` first when you run
that target alone. A workspace test run builds it automatically.

CI adds gates that `cargo xtask ci` does not run. Two need no runner setup.
Install the tool once and run both checks locally before a pull request:

```bash
cargo install cargo-machete --locked --version 0.9.1  # once
cargo machete                                         # declared but unused dependencies
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --workspace
```

Run the documentation command from `bash`, including on Windows: PowerShell
reads `VAR=value command` as a command name. CI also runs `cargo-deny`, the
`typos` check, and the separate `packaging-lint` workflow. Those need their own
tools or runner setup.

CI installs `cargo-nextest` 0.9.152 for the workspace test job. Setting
`.config/nextest.toml` pins that version locally; install it with:

```bash
cargo install cargo-nextest --locked --version 0.9.152
cargo nextest run --workspace --profile ci
cargo test --doc --workspace   # nextest does not run doctests
```

Nextest runs each test in its own process and caps app tests at four workers,
which keeps GPUI windows from exhausting the runner. The separate
`packaging-lint` workflow checks shell syntax, manifests, and release notice
files without a Rust build. The pre-push hook runs the gates this machine can
run, including the documentation build and the repository scripts.

## Pull Request Guidelines

- Describe the change clearly in your PR description.
- Include unit and wiring tests for new features or bug fixes.
- Update documentation if user-facing behavior, shortcuts, or setup requirements change.
- Verify performance when modifying paint, export, rendering, or document history logic.

## Commit Messages

Use [Conventional Commits](https://www.conventionalcommits.org) for pull request titles. `.github/workflows/lint-pr.yml` enforces the convention; there is no local commitlint hook.

```
<type>(<scope>): <subject>
```

- **Type** is one of: `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, `revert`.
- **Scope** (optional) names the affected module, e.g. `feat(editor)`, `fix(core)`.
- **Subject** uses the imperative mood, starts lowercase, is short (≤ 72 chars), and ends without a period.
- A **breaking change** is marked with `!` after the type/scope, or a `BREAKING CHANGE:` footer.

Examples:
- `feat(editor): add Delete-Layer delegation via EditorClient`
- `fix(core): guard zero-dimension print composite`
- `docs: clarify install steps for new contributors`

### Public surface

Describe changes in product and technical terms. Public documents must not link to files outside this repository or describe a runtime the project no longer ships.

## Code Standards

- **Application:** Native Rust with GPUI; `photrez-core` owns canonical document state, pixels, and history.
- **Headless adapters:** `photrez-storage` owns document IO and the file boundary; `photrez-agent` owns the MCP server and CLI and links no GPUI.
- **History Safety:** Always commit document state to history before executing destructive mutations.
- **Design:** Follow the product guidance in `docs/DESIGN.md` and `docs/UI_GUIDE.md`.

Thank you for contributing to Photrez!

## Release

One file owns the version: `crates/photrez/Cargo.toml`. Set it with `cargo xtask set-version <semver>`. The
command refuses a version shape it does not accept, refuses a lower release number than the one already set, and
restores the manifest byte for byte when `cargo metadata` reports something other than what it wrote. It prints
the version it read back.

A `v`-prefixed version tag runs `.github/workflows/release.yml`. The workflow is generated by
`dist generate` from `dist-workspace.toml`; do not hand-edit it. `dist` builds an archive for each configured
target, adds `LICENSE`, `NOTICE` and `THIRD_PARTY.md`, and generates a `.sha256` for every archive plus a
combined `SHA256SUMS`. The release title and notes come from `CHANGELOG.md`. Photrez is not code-signed, so
those checksums are the integrity check a user can perform.

Check the plan before publishing:

```
dist plan --tag v<version>
```

The plan lists the archives and checksum files the tag will produce. `dist build --tag v<version>` runs the
same packaging locally.
