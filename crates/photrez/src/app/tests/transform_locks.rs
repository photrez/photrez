//! Transformable-state gating for the Move frame.

use super::canvas_input::{history_cursor, set_tool, unlock_background_transform};
use super::*;
use crate::state::ToolId;
use gpui_kit::test::TestWindowExt as _;

/// A locked Background is not transformable, so Move paints no bounding box.
/// Unlocking it restores the frame, so the rule follows the locks, not the
/// background role.
#[gpui_kit::test]
fn a_locked_background_paints_no_transform_frame(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            assert!(
                app.transform_frame_for_test(cx).is_none(),
                "a locked Background paints no bounding box"
            );
            assert!(!app.canvas_overlay(cx).transform_controls);
        });
        super::canvas_input::unlock_background_transform(&content, cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            assert!(
                app.transform_frame_for_test(cx).is_some(),
                "unlocking the Background restores its frame"
            );
        });
    })
    .expect("test window remains open");
}

/// A project loaded from an older file can mark its bottom layer as the
/// Background without storing per-axis lock fields. The role still locks it,
/// so selecting that row paints no frame.
#[gpui_kit::test]
fn a_loaded_background_with_absent_lock_fields_paints_no_transform_frame(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let path = directory.path().join("background.ptz");
    std::fs::write(
        &path,
        super::commands::multi_layer_archive_with_background(),
    )
    .expect("background fixture is written");
    let file_io =
        super::LocalFileIo::new(directory.path(), directory.path().join("approvals.json"))
            .expect("file boundary opens");
    file_io
        .approve_path(&path)
        .expect("background fixture is approved");
    cx.update_window(window.into(), |_, window, cx| {
        content
            .update(cx, |app, cx| {
                app.open_startup_document_for_test(&path, &file_io, cx)
            })
            .expect("the background fixture opens");
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, _| {
                let row = state
                    .layers
                    .iter()
                    .find(|row| row.core_id.as_deref() == Some("bottom"))
                    .expect("the Background row projects");
                state.selected_layer = row.id;
                state.selected_layers = vec![row.id];
                state.active_tool = ToolId::Move;
                state.show_transform_controls = true;
            });
        });
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            assert!(
                app.transform_frame_for_test(cx).is_none(),
                "a Background locked by role paints no bounding box"
            );
            assert!(!app.canvas_overlay(cx).transform_controls);
        });
    })
    .expect("test window remains open");
}

/// An unlocked Background still refuses flip and reset.
#[gpui_kit::test]
fn a_background_refuses_flip_and_reset_from_the_move_bar_and_properties(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(400, 300, cx).expect("blank document");
        });
        unlock_background_transform(&content, cx);
        set_tool(&content, cx, ToolId::Move, 1.0);
        window.render_frame(cx);

        let flipped = |cx: &mut gpui_kit::App| {
            content
                .update(cx, |app, cx| {
                    app.selected_layer_for_cursor(cx)
                        .map(|(_, layer)| (layer.transform.flip_h, layer.is_background))
                })
                .expect("the Background stays selected")
        };
        assert_eq!(
            flipped(cx),
            (false, Some(true)),
            "the fixture starts unflipped"
        );
        let cursor = history_cursor(&content, cx);
        window.click("prop-flip-h", cx);
        window.render_frame(cx);
        assert!(!flipped(cx).0, "the properties flip refuses the Background");
        assert_eq!(
            history_cursor(&content, cx),
            cursor,
            "a refused properties flip writes no history"
        );

        window.click("opt-more", cx);
        window.render_frame(cx);
        window.click("opt-move-flip-h", cx);
        window.render_frame(cx);
        assert!(
            !flipped(cx).0,
            "the move overflow flip refuses the Background"
        );
        assert_eq!(
            history_cursor(&content, cx),
            cursor,
            "a refused move flip writes no history"
        );

        content.update(cx, |app, cx| {
            app.nudge_selected_layer(10.0, 5.0, cx)
                .expect("nudge applies");
        });
        window.render_frame(cx);
        let moved = content
            .read(cx)
            .selected_transform_for_test(cx)
            .expect("the Background has a transform");
        let cursor = history_cursor(&content, cx);
        window.click("prop-reset", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).selected_transform_for_test(cx),
            Some(moved),
            "the properties reset refuses the Background"
        );
        assert_eq!(
            history_cursor(&content, cx),
            cursor,
            "a refused reset writes no history"
        );
        window.click("opt-more", cx);
        window.render_frame(cx);
        if window.try_find("opt-more-panel").is_none() {
            window.click("opt-more", cx);
            window.render_frame(cx);
        }
        window.click("opt-move-reset", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).selected_transform_for_test(cx),
            Some(moved),
            "the move reset refuses the Background too"
        );
        assert_eq!(
            history_cursor(&content, cx),
            cursor,
            "the refused move reset writes no history"
        );
    })
    .expect("test window remains open");
}
