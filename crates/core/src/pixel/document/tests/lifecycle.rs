// Storage lifecycle: a document owner keeps its own pixel storage, removing a
// layer releases that layer's storage, a removed layer's epoch is rejected while
// history depth survives, and the per-layer epoch counters start at zero and stay
// independent.
use super::{reg, tile};

#[test]
fn document_owners_do_not_share_pixel_storage() {
    let mut first = reg();
    first.add_layer("L1", 64, 64, vec![0; 64 * 64 * 4]).unwrap();
    first.add_layer("L2", 32, 32, vec![0; 32 * 32 * 4]).unwrap();
    assert!(first.get_layer("L1").is_some());
    assert!(first.get_layer("L2").is_some());

    // Dropping an owner releases its storage; a second owner never sees it.
    drop(first);
    let mut second = reg();
    second.add_layer("L1", 8, 8, vec![0; 8 * 8 * 4]).unwrap();
    assert!(second.get_layer("L1").is_some());
    assert!(second.get_layer("L2").is_none());
}

#[test]
fn remove_layer_releases_storage() {
    let mut r = reg();
    r.add_layer("L1", 64, 64, vec![0; 64 * 64 * 4]).unwrap();
    r.remove_layer("L1");
    assert!(r.get_layer("L1").is_none());
}

// Removal drops pixel storage but NOT the document-level history stream (layer
// removal in `pixel/document/access.rs` vs the stream in
// `pixel/document/history.rs`): the epoch probe must reject the gone layer while
// the read-only history stream keeps reporting the entry, so a failed epoch read
// can never be read back as "no history exists".
fn history_report(r: &crate::pixel::Document) -> (usize, usize, Vec<String>) {
    let mut affected: Vec<String> = r
        .history
        .entries
        .iter()
        .flat_map(|e| match &e.payload {
            crate::engine::history::EntryPayload::Pixel { layer_id, .. } => vec![layer_id.clone()],
            crate::engine::history::EntryPayload::MultiPixel { deltas } => {
                deltas.iter().map(|d| d.layer_id.clone()).collect()
            }
            crate::engine::history::EntryPayload::Native { .. }
            | crate::engine::history::EntryPayload::Mask { .. } => Vec::new(),
        })
        .collect();
    affected.sort();
    affected.dedup();
    (r.history.entries.len(), r.history.cursor(), affected)
}

#[test]
fn removed_layer_epoch_rejects_but_history_depth_survives() {
    let mut r = reg();
    r.add_layer("L1", 64, 64, vec![0; 64 * 64 * 4]).unwrap();
    let seeded = r.apply_pixel_patch("L1", vec![tile(0, 0, 8, 8, 9)]);
    assert!(
        seeded.is_some(),
        "the patch applies while the layer is alive"
    );

    r.remove_layer("L1");

    assert_eq!(r.get_epoch("L1").unwrap_err(), "layer not initialized: L1");
    let first = history_report(&r);
    let second = history_report(&r);
    assert_eq!(first, second, "two identical read-only calls agree");
    assert_eq!(first.0, 1, "the entry survives the layer removal");
    assert_eq!(first.2, vec!["L1".to_string()]);
}

#[test]
fn resize_layer_recreates_dimensions() {
    let mut r = reg();
    r.add_layer("L1", 64, 64, vec![0; 64 * 64 * 4]).unwrap();
    // Mutate, then "resize" to 32x32 -- old 64x64 index math must no longer apply.
    r.add_layer("L1", 32, 32, vec![1; 32 * 32 * 4]).unwrap();
    let layer = r.get_layer("L1").unwrap();
    assert_eq!(layer.width, 32);
    assert_eq!(layer.height, 32);
    assert_eq!(layer.to_row_major().len(), 32 * 32 * 4);
    // Old 64x64 offset (row 1 at x0,y64) is now out of bounds for the new buffer.
    assert_eq!(layer.to_row_major()[0], 1);
}

#[test]
fn same_layer_id_in_different_documents_isolated() {
    let mut a = reg();
    let mut b = reg();
    a.add_layer("L", 64, 64, vec![0; 64 * 64 * 4]).unwrap();
    b.add_layer("L", 64, 64, vec![0; 64 * 64 * 4]).unwrap();
    // Mutate only A's "L" through the canonical COW seam.
    a.get_layer_mut("L").unwrap().cow_batch(
        &[crate::raster::state_node::RegionChange::new(
            0,
            0,
            1,
            1,
            vec![42, 42, 42, 42],
        )],
        1,
    );
    // B's "L" canonical must be unchanged (still all-zero).
    let b_layer = b.get_layer("L").unwrap();
    assert!(
        b_layer.to_row_major().iter().all(|&v| v == 0),
        "B isolated from A"
    );
    let a_layer = a.get_layer("L").unwrap();
    assert_eq!(a_layer.to_row_major()[0], 42);
}

// -- Epoch --

#[test]
fn epoch_starts_zero_and_increments_on_mutation() {
    let mut r = reg();
    r.add_layer("L1", 64, 64, vec![0u8; 64 * 64 * 4]).unwrap();
    assert_eq!(r.get_epoch("L1").unwrap(), 0);
    r.apply_pixel_patch("L1", vec![tile(0, 0, 32, 32, 5)]);
    assert_eq!(r.get_epoch("L1").unwrap(), 1);
    r.undo_pixel();
    assert_eq!(r.get_epoch("L1").unwrap(), 2);
    r.redo_pixel();
    assert_eq!(r.get_epoch("L1").unwrap(), 3);
}

#[test]
fn document_epoch_per_layer_independent() {
    let mut r = reg();
    r.add_layer("L1", 64, 64, vec![0; 64 * 64 * 4]).unwrap();
    r.add_layer("L2", 64, 64, vec![0; 64 * 64 * 4]).unwrap();
    assert_eq!(r.get_epoch("L1").unwrap(), 0);
    r.apply_pixel_patch("L1", vec![tile(0, 0, 32, 32, 3)]);
    assert_eq!(r.get_epoch("L1").unwrap(), 1);
    // L2 untouched.
    assert_eq!(r.get_epoch("L2").unwrap(), 0);
}

#[test]
fn gc_reclaims_undone_and_evicted_layers_while_keeping_undoable_deleted_layers() {
    use crate::protocol::Command;

    let mut r = reg();
    r.add_layer("keep", 2, 2, vec![1; 16]).unwrap();
    r.add_layer("deleted", 2, 2, vec![2; 16]).unwrap();
    r.add_layer("undone", 2, 2, vec![3; 16]).unwrap();

    r.apply_command((
        Command::AddLayer {
            id: "keep".into(),
            name: "keep".into(),
            width: 2.0,
            height: 2.0,
            index: 0,
            x: None,
            y: None,
            layer_type: None,
            shape_params: None,
            text_data: None,
        },
        None,
    ))
    .unwrap();
    r.apply_command((
        Command::AddLayer {
            id: "deleted".into(),
            name: "deleted".into(),
            width: 2.0,
            height: 2.0,
            index: 0,
            x: None,
            y: None,
            layer_type: None,
            shape_params: None,
            text_data: None,
        },
        None,
    ))
    .unwrap();
    r.apply_command((
        Command::DeleteLayer {
            id: "deleted".into(),
        },
        None,
    ))
    .unwrap();

    // While DeleteLayer is still in history, "deleted" stays resident for Undo.
    assert!(r.get_layer("deleted").is_some());

    // Add "undone", undo it, then commit a new forward entry to truncate redo.
    r.apply_command((
        Command::AddLayer {
            id: "undone".into(),
            name: "undone".into(),
            width: 2.0,
            height: 2.0,
            index: 0,
            x: None,
            y: None,
            layer_type: None,
            shape_params: None,
            text_data: None,
        },
        None,
    ))
    .unwrap();
    r.apply_command((Command::Undo, None)).unwrap();
    assert!(r.get_layer("undone").is_some());
    r.apply_command((
        Command::Rename {
            id: "keep".into(),
            name: "keep-renamed".into(),
        },
        None,
    ))
    .unwrap();
    assert!(
        r.get_layer("undone").is_none(),
        "redo-truncated layer must be reclaimed"
    );
    assert!(
        r.get_layer("deleted").is_some(),
        "undoable deleted layer must remain reachable"
    );

    // Evict all history entries via byte budget after a pixel edit.
    r.apply_pixel_patch("keep", vec![tile(0, 0, 2, 2, 9)])
        .unwrap();
    r.trim_to_byte_budget(0);
    assert!(
        r.get_layer("deleted").is_none(),
        "evicted deleted layer must be reclaimed"
    );
    assert!(
        r.get_layer("keep").is_some(),
        "live layer must remain resident"
    );
}
