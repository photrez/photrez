// Integration test setup helpers may expect on precondition failures.
#![allow(clippy::expect_used)]

use std::path::PathBuf;

use photrez_agent::agent::{Agent, Operation};
use photrez_core::pixel::export::{decode_png_into, encode_grayscale_png};

fn temp_dir(label: &str) -> PathBuf {
    let unique = format!(
        "photrez-agent-mask-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    );
    let dir = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    std::fs::canonicalize(&dir).expect("canonicalize temp dir")
}

#[test]
fn agent_mask_clipping_inspect_and_render_workflow() {
    let dir = temp_dir("workflow");
    let agent = Agent::new(std::slice::from_ref(&dir), std::slice::from_ref(&dir)).expect("agent");

    let base_ptz = dir.join("base.ptz");
    agent
        .run(Operation::CreateDocument {
            document_id: "doc1".into(),
            name: "MaskTest".into(),
            width: 4.0,
            height: 4.0,
            output: base_ptz.clone(),
        })
        .expect("create doc");

    let with_shape = dir.join("shape.ptz");
    agent
        .run(Operation::AddShapeLayer {
            path: base_ptz,
            layer_id: "red".into(),
            name: "Red".into(),
            width: 4.0,
            height: 4.0,
            x: 0.0,
            y: 0.0,
            kind: "rect".into(),
            radius: None,
            fill_color: Some("#ff0000".into()),
            fill_gradient: None,
            stroke_color: None,
            stroke_width: None,
            stroke_enabled: Some(false),
            arrow_head: None,
            output: with_shape.clone(),
        })
        .expect("add red shape");

    // Import grayscale PNG mask: left half 0, right half 255.
    let mut mask_gray = vec![0u8; 16];
    for y in 0..4 {
        mask_gray[y * 4 + 2] = 255;
        mask_gray[y * 4 + 3] = 255;
    }
    let mask_png = dir.join("mask.png");
    std::fs::write(
        &mask_png,
        encode_grayscale_png(4, 4, &mask_gray).expect("encode mask"),
    )
    .expect("write mask png");

    let masked_ptz = dir.join("masked.ptz");
    agent
        .run(Operation::AddLayerMask {
            path: with_shape,
            layer_id: "red".into(),
            mode: Some("reveal_all".into()),
            mask_image: Some(mask_png),
            output: masked_ptz.clone(),
        })
        .expect("add mask");

    // Inspect reports mask metadata and clipping_mask flag.
    let inspected = agent
        .run(Operation::Inspect {
            path: masked_ptz.clone(),
        })
        .expect("inspect");
    let red_layer = inspected["layers"]
        .as_array()
        .expect("layers")
        .iter()
        .find(|l| l["layer_id"] == "red")
        .expect("red layer");
    assert_eq!(red_layer["mask"]["enabled"], true);
    assert_eq!(red_layer["mask"]["uniform"], false);
    assert_eq!(red_layer["clipping_mask"], false);

    // Render masked document: left half is masked out (transparent), right half is red.
    let rendered_png = dir.join("rendered.png");
    agent
        .run(Operation::Render {
            path: masked_ptz.clone(),
            output: rendered_png.clone(),
        })
        .expect("render");
    let png_bytes = std::fs::read(&rendered_png).expect("read png");
    let mut rgba = vec![0u8; 64];
    decode_png_into(&png_bytes, &mut rgba).expect("decode rendered");
    assert_eq!(&rgba[0..4], &[0, 0, 0, 0]);
    assert_eq!(&rgba[8..12], &[255, 0, 0, 255]);

    let inverted_ptz = dir.join("inverted.ptz");
    agent
        .run(Operation::SetLayerMaskOptions {
            path: masked_ptz,
            layer_id: "red".into(),
            enabled: None,
            inverted: Some(true),
            linked: Some(false),
            output: inverted_ptz.clone(),
        })
        .expect("set options");
    let opts_inspect = agent
        .run(Operation::Inspect {
            path: inverted_ptz.clone(),
        })
        .expect("inspect options");
    let opts_red = opts_inspect["layers"]
        .as_array()
        .expect("layers")
        .iter()
        .find(|l| l["layer_id"] == "red")
        .expect("red layer");
    assert_eq!(opts_red["mask"]["inverted"], true);
    assert_eq!(opts_red["mask"]["linked"], false);
    let clipped_ptz = dir.join("clipped.ptz");
    agent
        .run(Operation::SetClippingMask {
            path: inverted_ptz,
            layer_id: "red".into(),
            clipped: true,
            output: clipped_ptz.clone(),
        })
        .expect("set clipping");
    let removed_ptz = dir.join("removed.ptz");
    agent
        .run(Operation::RemoveLayerMask {
            path: clipped_ptz,
            layer_id: "red".into(),
            output: removed_ptz.clone(),
        })
        .expect("remove mask");

    let final_inspect = agent
        .run(Operation::Inspect { path: removed_ptz })
        .expect("inspect final");
    let final_red = final_inspect["layers"]
        .as_array()
        .expect("layers")
        .iter()
        .find(|l| l["layer_id"] == "red")
        .expect("red layer");
    assert!(final_red["mask"].is_null());
    assert_eq!(final_red["clipping_mask"], true);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cli_mask_and_clipping_subcommands_round_trip() {
    let dir = temp_dir("cli");
    let bin = env!("CARGO_BIN_EXE_photrez-agent");
    let run = |args: &[&str]| -> serde_json::Value {
        let out = std::process::Command::new(bin)
            .args(args)
            .output()
            .expect("spawn photrez-agent");
        assert!(
            out.status.success(),
            "command failed: {:?}\nstdout: {}\nstderr: {}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        serde_json::from_slice(&out.stdout).expect("valid json stdout")
    };
    let dir_str = dir.to_str().expect("utf8 dir");
    let base = dir.join("base.ptz");
    let layer = dir.join("layer.ptz");
    let masked = dir.join("masked.ptz");
    let opts = dir.join("opts.ptz");
    let clipped = dir.join("clipped.ptz");
    let removed = dir.join("removed.ptz");

    run(&[
        "create-document",
        "--write-root",
        dir_str,
        "--document_id",
        "cli-doc",
        "--name",
        "CliDoc",
        "--width",
        "4",
        "--height",
        "4",
        "--json",
        base.to_str().expect("utf8"),
    ]);
    run(&[
        "add-layer",
        "--read-root",
        dir_str,
        "--write-root",
        dir_str,
        "--layer",
        "top",
        "--name",
        "Top",
        "--width",
        "4",
        "--height",
        "4",
        "--json",
        base.to_str().expect("utf8"),
        layer.to_str().expect("utf8"),
    ]);
    let add_res = run(&[
        "add-layer-mask",
        "--read-root",
        dir_str,
        "--write-root",
        dir_str,
        "--layer",
        "top",
        "--mode",
        "hide_all",
        "--json",
        layer.to_str().expect("utf8"),
        masked.to_str().expect("utf8"),
    ]);
    assert_eq!(add_res["ok"], true);
    let opt_res = run(&[
        "set-layer-mask-options",
        "--read-root",
        dir_str,
        "--write-root",
        dir_str,
        "--layer",
        "top",
        "--inverted",
        "true",
        "--linked",
        "false",
        "--json",
        masked.to_str().expect("utf8"),
        opts.to_str().expect("utf8"),
    ]);
    assert_eq!(opt_res["ok"], true);
    assert_eq!(opt_res["changed"], true);
    let opts_insp = run(&[
        "inspect",
        "--read-root",
        dir_str,
        "--json",
        opts.to_str().expect("utf8"),
    ]);
    let opts_top = opts_insp["layers"]
        .as_array()
        .expect("layers")
        .iter()
        .find(|l| l["layer_id"] == "top")
        .expect("top");
    assert_eq!(opts_top["mask"]["inverted"], true);
    assert_eq!(opts_top["mask"]["linked"], false);
    let clip_res = run(&[
        "set-clipping-mask",
        "--read-root",
        dir_str,
        "--write-root",
        dir_str,
        "--layer",
        "top",
        "--clipped",
        "true",
        "--json",
        opts.to_str().expect("utf8"),
        clipped.to_str().expect("utf8"),
    ]);
    assert_eq!(clip_res["ok"], true);
    let rem_res = run(&[
        "remove-layer-mask",
        "--read-root",
        dir_str,
        "--write-root",
        dir_str,
        "--layer",
        "top",
        "--json",
        clipped.to_str().expect("utf8"),
        removed.to_str().expect("utf8"),
    ]);
    assert_eq!(rem_res["ok"], true);
    let insp = run(&[
        "inspect",
        "--read-root",
        dir_str,
        "--json",
        removed.to_str().expect("utf8"),
    ]);
    let top = insp["layers"]
        .as_array()
        .expect("layers")
        .iter()
        .find(|l| l["layer_id"] == "top")
        .expect("top");
    assert!(top["mask"].is_null());
    assert_eq!(top["clipping_mask"], true);

    let _ = std::fs::remove_dir_all(&dir);
}
