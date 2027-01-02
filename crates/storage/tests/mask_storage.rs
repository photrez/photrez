// Integration test setup helpers may expect on precondition failures.
#![allow(clippy::expect_used)]

use std::io::Write;
use std::path::PathBuf;

use photrez_core::pixel::export::encode_grayscale_png;
use photrez_core::protocol::Command;
use photrez_storage::document::{LoadedDocument, load_document_candidate};
use photrez_storage::file_io::RootFileIo;
use photrez_storage::save_stream::SaveStream;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(label: &str) -> Self {
        let unique = format!(
            "photrez-mask-storage-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(std::fs::canonicalize(&dir).expect("canonicalize temp dir"))
    }

    fn path(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        if self.0.exists() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[test]
fn ptz_v4_round_trip_preserves_uniform_and_painted_masks_and_clipping() {
    let guard = TempDirGuard::new("roundtrip");
    let dir = guard.path().clone();
    let files =
        RootFileIo::new(std::slice::from_ref(&dir), std::slice::from_ref(&dir)).expect("root io");
    let path = dir.join("masked.ptz");

    let mut loaded =
        LoadedDocument::seeded_background("doc1".into(), "Masked".into(), 4, 4, vec![255; 64])
            .expect("seed bg");
    loaded
        .document
        .add_layer("top", 4, 4, [255, 0, 0, 255].repeat(16))
        .expect("seed top");
    loaded
        .document
        .apply_command((
            Command::AddLayer {
                id: "top".into(),
                name: "Top".into(),
                width: 4.0,
                height: 4.0,
                index: 0,
                x: None,
                y: None,
                layer_type: None,
                shape_params: None,
                text_data: None,
            },
            None,
        ))
        .expect("add top");
    loaded
        .document
        .apply_command((
            Command::AddLayerMask {
                id: "top".into(),
                default_value: 255,
            },
            None,
        ))
        .expect("add mask");
    loaded
        .document
        .write_mask_region("top", 0, 0, 2, 4, vec![0; 8])
        .expect("paint mask");
    loaded
        .document
        .apply_command((
            Command::SetClippingMask {
                id: "top".into(),
                clipped: true,
            },
            None,
        ))
        .expect("set clipping");
    loaded
        .document
        .apply_command((
            Command::AddLayerMask {
                id: "background".into(),
                default_value: 255,
            },
            None,
        ))
        .expect("add uniform mask");

    loaded
        .save_to_no_replace(&files, &path, &SaveStream)
        .expect("save v4");

    let bytes = std::fs::read(&path).expect("read archive");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).expect("open zip");
    assert!(zip.by_name("masks/top.png").is_ok());
    assert!(zip.by_name("masks/background.png").is_err());

    let reopened = load_document_candidate(&files, &path).expect("reload v4");
    let top_layer = reopened
        .content_snapshot()
        .layers
        .iter()
        .find(|l| l.id == "top")
        .expect("top layer");
    assert!(top_layer.is_clipped());
    assert!(top_layer.mask.is_some());
    let top_mask = reopened.document.get_mask("top").expect("top mask");
    assert_eq!(top_mask.pixel_at(0, 0), 0);
    assert_eq!(top_mask.pixel_at(3, 3), 255);

    let bg_mask = reopened.document.get_mask("background").expect("bg mask");
    assert!(bg_mask.grid().is_uniform());
    assert_eq!(bg_mask.grid().byte_size(), 0);
}

fn write_custom_zip(path: &PathBuf, entries: &[(&str, &[u8])]) {
    let file = std::fs::File::create(path).expect("create zip");
    let mut zip = ZipWriter::new(file);
    for (name, data) in entries {
        zip.start_file(*name, SimpleFileOptions::default())
            .expect("start entry");
        zip.write_all(data).expect("write entry");
    }
    zip.finish().expect("finish zip");
}

#[test]
fn loader_rejects_path_traversal_orphan_and_mismatched_mask_entries() {
    let guard = TempDirGuard::new("security");
    let dir = guard.path().clone();
    let files =
        RootFileIo::new(std::slice::from_ref(&dir), std::slice::from_ref(&dir)).expect("root io");
    let valid_layer_png = photrez_core::pixel::export::encode_image(4, 4, &[255; 64], "png", 100)
        .expect("encode layer");
    let valid_mask_png = encode_grayscale_png(4, 4, &[128; 16]).expect("encode mask");
    let wrong_dim_mask_png = encode_grayscale_png(2, 2, &[128; 4]).expect("encode 2x2 mask");

    let doc_with_mask = r#"{
        "format": "photrez-ptz",
        "version": 4,
        "id": "doc1",
        "name": "Bad",
        "width": 4,
        "height": 4,
        "layers": [{
            "id": "l1",
            "name": "L1",
            "type": "raster",
            "visible": true,
            "opacity": 1.0,
            "locked": false,
            "blendMode": "normal",
            "transform": {"x":0,"y":0,"scaleX":1,"scaleY":1,"rotation":0,"flipH":false,"flipV":false},
            "width": 4,
            "height": 4,
            "mask": {
                "enabled": true,
                "inverted": false,
                "linked": true,
                "defaultValue": 255,
                "width": 4,
                "height": 4,
                "transform": {"x":0,"y":0,"scaleX":1,"scaleY":1,"rotation":0,"flipH":false,"flipV":false}
            }
        }]
    }"#;

    let traversal_path = dir.join("traversal.ptz");
    write_custom_zip(
        &traversal_path,
        &[
            ("document.json", doc_with_mask.as_bytes()),
            ("layers/l1.png", &valid_layer_png),
            ("masks/../escape.png", &valid_mask_png),
        ],
    );
    assert!(load_document_candidate(&files, &traversal_path).is_err());

    let mismatch_path = dir.join("mismatch.ptz");
    write_custom_zip(
        &mismatch_path,
        &[
            ("document.json", doc_with_mask.as_bytes()),
            ("layers/l1.png", &valid_layer_png),
            ("masks/l1.png", &wrong_dim_mask_png),
        ],
    );
    assert!(load_document_candidate(&files, &mismatch_path).is_err());

    let corrupt_path = dir.join("corrupt.ptz");
    write_custom_zip(
        &corrupt_path,
        &[
            ("document.json", doc_with_mask.as_bytes()),
            ("layers/l1.png", &valid_layer_png),
            ("masks/l1.png", b"not-a-png"),
        ],
    );
    assert!(load_document_candidate(&files, &corrupt_path).is_err());

    let orphan_path = dir.join("orphan.ptz");
    write_custom_zip(
        &orphan_path,
        &[
            ("document.json", doc_with_mask.as_bytes()),
            ("layers/l1.png", &valid_layer_png),
            ("masks/l1.png", &valid_mask_png),
            ("masks/orphan.png", &valid_mask_png),
        ],
    );
    assert!(load_document_candidate(&files, &orphan_path).is_err());
}
