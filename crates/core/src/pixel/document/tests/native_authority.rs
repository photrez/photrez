//! Native authority command surface: the per-document native `DocumentCore`
//! serves the AUTHORITY methods through the real `Document`.

use super::tile;
use crate::engine::DocumentCore;
use crate::pixel::Document;
use crate::protocol::{Command, CommandResult, DocumentVersion, HistoryQuery};

fn envelope(cmd: Command) -> (Command, Option<DocumentVersion>) {
    (cmd, None)
}

/// The document's own engine: the pixel owner and the history owner are one
/// object, so there is no namespace lookup and no missing-document branch.
fn engine_for(reg: &mut Document) -> &mut DocumentCore {
    &mut reg.history
}

#[test]
fn native_apply_add_layer_records_entry_and_bumps_version_and_snapshot() {
    let mut reg = Document::new();
    let res: CommandResult = engine_for(&mut reg)
        .apply(envelope(Command::AddLayer {
            id: "bg-id".to_string(),
            name: "bg".to_string(),
            width: 100.0,
            height: 100.0,
            index: 0,
            x: None,
            y: None,
            layer_type: None,
            shape_params: None,
            text_data: None,
        }))
        .expect("apply AddLayer");

    assert_eq!(res.document_version, 1, "version advanced on apply");

    // history_query shows the single applied entry at the tip.
    let q: HistoryQuery = reg.history.history_query();
    assert_eq!(q.entries.len(), 1, "one history entry");
    assert_eq!(q.cursor, 1, "cursor at tip");

    // view() reflects the applied layer.
    let snap = reg.history.view();
    assert_eq!(snap.layers.len(), 1);
    assert_eq!(snap.layers[0].name, "bg");
}

#[test]
fn native_metadata_undo_redo_steps_cursor() {
    let mut reg = Document::new();
    engine_for(&mut reg)
        .apply(envelope(Command::AddLayer {
            id: "L-id".to_string(),
            name: "L".to_string(),
            width: 100.0,
            height: 100.0,
            index: 0,
            x: None,
            y: None,
            layer_type: None,
            shape_params: None,
            text_data: None,
        }))
        .expect("apply"); // v1, cursor 1

    // Undo: cursor steps back one; DocumentVersion advances one step.
    engine_for(&mut reg)
        .apply(envelope(Command::Undo))
        .expect("undo");
    let q1: HistoryQuery = reg.history.history_query();
    assert_eq!(q1.cursor, 0, "undo moved cursor to 0");

    // Redo: cursor steps forward again.
    engine_for(&mut reg)
        .apply(envelope(Command::Redo))
        .expect("redo");
    let q2: HistoryQuery = reg.history.history_query();
    assert_eq!(q2.cursor, 1, "redo moved cursor back to tip");
}

/// One cursor, one executor: `Command::Undo`/`Command::Redo` must step the
/// pixel history cursor when the tip is a `Pixel` entry. Before this,
/// `Command::Undo` returned an empty delta and left the cursor put while
/// `undo_pixel` moved it, so which side executed a pixel step depended on
/// the payload kind at the call site instead of on a contract.
#[test]
fn undo_command_steps_the_pixel_cursor_and_returns_the_before_tiles() {
    let mut reg = Document::new();
    reg.add_layer("L1", 8, 8, vec![0; 8 * 8 * 4]).unwrap();
    // One stroke: all-zero tile -> all-10 tile.
    reg.apply_pixel_patch("L1", vec![tile(0, 0, 8, 8, 10)]);
    assert_eq!(reg.history_cursor(), 1, "stroke recorded");

    let res: CommandResult = reg
        .apply_command(envelope(Command::Undo))
        .expect("undo onto a pixel entry");

    assert_eq!(
        reg.history_cursor(),
        0,
        "Command::Undo must step the pixel cursor by exactly 1"
    );

    let handoff = &res
        .pixel_patches
        .as_ref()
        .expect("Command::Undo must hand the pixel tiles back to the host")[0];
    assert_eq!(handoff.layer_id, "L1");
    assert_eq!(handoff.tiles.len(), 1, "one dirty tile for an 8x8 layer");
    let t = &handoff.tiles[0];
    assert_eq!((t.x, t.y, t.w, t.h), (0, 0, 8, 8));
    assert!(
        t.data.iter().all(|b| *b == 0),
        "undo hands back the BEFORE tile bytes, not the after bytes"
    );
    assert_eq!(
        handoff.epoch,
        reg.get_epoch("L1").unwrap(),
        "handoff epoch names the canonical state the tiles belong to"
    );
    assert_eq!(
        handoff.version,
        reg.history_version(),
        "handoff version names the cursor the step landed on"
    );

    // Redo is symmetric and returns the after bytes.
    let res: CommandResult = reg
        .apply_command(envelope(Command::Redo))
        .expect("redo onto a pixel entry");
    assert_eq!(reg.history_cursor(), 1, "redo steps forward");
    let handoff = &res.pixel_patches.as_ref().expect("redo hands tiles back")[0];
    assert_eq!(handoff.tiles.len(), 1);
    assert!(
        handoff.tiles[0].data.iter().all(|b| *b == 10),
        "redo hands back the AFTER tile bytes"
    );
}

/// The canonical buffer is the pixel owner, so a `Command::Undo` pixel step
/// must land in the `PixelLayer` itself. Without this the cursor moves but
/// the pixels do not, which is a silent no-op undo.
#[test]
fn undo_command_writes_the_before_pixels_into_the_canonical_buffer() {
    let mut reg = Document::new();
    reg.add_layer("L1", 1, 1, vec![0, 0, 0, 255]).unwrap();
    reg.apply_pixel_patch("L1", vec![tile(0, 0, 1, 1, 11)]);
    assert_eq!(reg.get_layer("L1").unwrap().to_row_major()[0], 11);

    let res: CommandResult = reg.apply_command(envelope(Command::Undo)).expect("undo");
    assert!(res.pixel_patches.is_some(), "tiles handed back");
    assert_eq!(
        reg.get_layer("L1").unwrap().to_row_major()[0],
        0,
        "canonical buffer must carry the restored pixels"
    );

    let epoch_after_undo = reg.get_epoch("L1").unwrap();
    let _: CommandResult = reg.apply_command(envelope(Command::Redo)).expect("redo");
    assert_eq!(
        reg.get_epoch("L1").unwrap(),
        epoch_after_undo + 1,
        "each pixel step bumps the layer epoch so the host cache re-reads"
    );
    assert_eq!(reg.get_layer("L1").unwrap().to_row_major()[0], 11);
}

/// A metadata tip keeps the existing walker behaviour: no pixel handoff at
/// all, so the host can still tell "Rust restored metadata" from "Rust
/// restored pixels".
#[test]
fn undo_command_on_a_metadata_entry_returns_no_pixel_handoff() {
    let mut reg = Document::new();
    let eng = engine_for(&mut reg);
    eng.apply(envelope(Command::AddLayer {
        id: "L-id".to_string(),
        name: "L".to_string(),
        width: 100.0,
        height: 100.0,
        index: 0,
        x: None,
        y: None,
        layer_type: None,
        shape_params: None,
        text_data: None,
    }))
    .expect("apply AddLayer");

    let res: CommandResult = reg
        .apply_command(envelope(Command::Undo))
        .expect("undo onto metadata");
    assert!(
        res.pixel_patches.is_none(),
        "a metadata undo must not claim a pixel step"
    );
}

#[test]
fn native_engines_are_isolated_per_document() {
    let mut a = Document::new();
    let mut b = Document::new();

    // Two owners have two independent histories.
    engine_for(&mut a)
        .apply(envelope(Command::AddLayer {
            id: "A-id".to_string(),
            name: "A".to_string(),
            width: 100.0,
            height: 100.0,
            index: 0,
            x: None,
            y: None,
            layer_type: None,
            shape_params: None,
            text_data: None,
        }))
        .expect("apply A");
    engine_for(&mut b)
        .apply(envelope(Command::AddLayer {
            id: "B-id".to_string(),
            name: "B".to_string(),
            width: 100.0,
            height: 100.0,
            index: 0,
            x: None,
            y: None,
            layer_type: None,
            shape_params: None,
            text_data: None,
        }))
        .expect("apply B");

    let qa: HistoryQuery = a.history.history_query();
    let qb: HistoryQuery = b.history.history_query();
    assert_eq!(qa.entries.len(), 1);
    assert_eq!(qb.entries.len(), 1);
    assert_eq!(a.history.view().layers[0].name, "A");
    assert_eq!(b.history.view().layers[0].name, "B");
    // Cross-check: A's engine has no knowledge of B's layer.
    assert!(a.history.view().layers.iter().all(|l| l.name == "A"));
}

#[test]
fn stale_expected_version_is_rejected_with_the_version_mismatch_code() {
    let mut reg = Document::new();
    let err = reg
        .history
        .apply((Command::ClearSelection, Some(999)))
        .expect_err("a stale expected version is refused");
    assert_eq!(err.code, "E_VERSION_MISMATCH");
    assert_eq!(
        err.to_string(),
        format!("E_VERSION_MISMATCH: {}", err.message)
    );
}

#[test]
fn write_regions_atomic_commits_and_replays_multiple_layers_in_one_step() {
    let mut reg = Document::new();
    reg.add_layer("L1", 4, 4, vec![10u8; 4 * 4 * 4]).unwrap();
    reg.add_layer("L2", 4, 4, vec![20u8; 4 * 4 * 4]).unwrap();

    let (handoffs, _version) = reg
        .write_regions_atomic(vec![
            crate::pixel::LayerRegionWrite {
                layer_id: "L1".to_string(),
                x: 0,
                y: 0,
                width: 2,
                height: 2,
                rgba: vec![0u8; 2 * 2 * 4],
            },
            crate::pixel::LayerRegionWrite {
                layer_id: "L2".to_string(),
                x: 1,
                y: 1,
                width: 2,
                height: 2,
                rgba: vec![99u8; 2 * 2 * 4],
            },
        ])
        .expect("atomic multi-layer write succeeds");
    assert_eq!(handoffs.len(), 2);
    assert_eq!(reg.history_cursor(), 1, "one atomic history entry");
    assert_eq!(
        reg.get_layer("L1").unwrap().read_region(0, 0, 1, 1),
        vec![0, 0, 0, 0]
    );
    assert_eq!(
        reg.get_layer("L2").unwrap().read_region(1, 1, 1, 1),
        vec![99, 99, 99, 99]
    );

    let undo = reg.apply_command(envelope(Command::Undo)).expect("undo");
    let undo_patches = undo.pixel_patches.expect("undo returns pixel patches");
    assert_eq!(undo_patches.len(), 2, "both layers restored in one undo");
    assert_eq!(reg.history_cursor(), 0);
    assert_eq!(
        reg.get_layer("L1").unwrap().read_region(0, 0, 1, 1),
        vec![10, 10, 10, 10]
    );
    assert_eq!(
        reg.get_layer("L2").unwrap().read_region(1, 1, 1, 1),
        vec![20, 20, 20, 20]
    );

    let redo = reg.apply_command(envelope(Command::Redo)).expect("redo");
    let redo_patches = redo.pixel_patches.expect("redo returns pixel patches");
    assert_eq!(redo_patches.len(), 2, "both layers re-applied in one redo");
    assert_eq!(reg.history_cursor(), 1);
    assert_eq!(
        reg.get_layer("L1").unwrap().read_region(0, 0, 1, 1),
        vec![0, 0, 0, 0]
    );
    assert_eq!(
        reg.get_layer("L2").unwrap().read_region(1, 1, 1, 1),
        vec![99, 99, 99, 99]
    );
}
