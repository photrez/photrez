//! The live loading overlay around document opening.

use super::*;
use gpui_kit::test::TestWindowExt as _;

/// The overlay paints a dialog-styled card (not bare text) over the workspace.
#[gpui_kit::test]
fn the_loading_overlay_mounts_its_card(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.state_for_test().update(cx, |state, cx| {
                state.loading = Some(crate::state::LoadingState::Indeterminate);
                cx.notify();
            });
        });
        window.render_frame(cx);
        let bounds = window.find("loading-card").bounds();
        assert!(
            f32::from(bounds.size.width) > 0.0 && f32::from(bounds.size.height) > 0.0,
            "the loading card is laid out"
        );
        if let Some(canvas) = window.try_find("canvas-hitbox") {
            let canvas = canvas.bounds();
            let scrim = window.find("loading-scrim").bounds();
            let shield = window.find("loading-shield").bounds();
            assert!(
                (f32::from(scrim.origin.x) - f32::from(canvas.origin.x)).abs() < 1.0,
                "scrim starts at workspace left inset: scrim={scrim:?} canvas={canvas:?}"
            );
            assert!(
                (f32::from(scrim.size.width) - f32::from(canvas.size.width)).abs() < 1.0,
                "scrim stays inside workspace width: scrim={scrim:?} canvas={canvas:?}"
            );
            assert!(
                f32::from(shield.origin.x).abs() < 1.0 && f32::from(shield.size.width) > f32::from(scrim.size.width),
                "transparent click shield spans full window below titlebar: shield={shield:?}"
            );
            let card_centre = f32::from(bounds.origin.x) + f32::from(bounds.size.width) / 2.0;
            let canvas_centre = f32::from(canvas.origin.x) + f32::from(canvas.size.width) / 2.0;
            assert!(
                (card_centre - canvas_centre).abs() < 1.0,
                "the card centres on the canvas column: card {card_centre} vs canvas {canvas_centre}"
            );
        }
    })
    .expect("test window remains open");
}

/// The open action starts the loading overlay before the background load and
/// clears it after the document installs.
#[gpui_kit::test]
fn opening_a_project_shows_and_clears_the_loading_overlay(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    let path = directory.path().join("second.ptz");
    std::fs::write(&path, super::commands::multi_layer_archive_with(false))
        .expect("second fixture is written");

    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.open_path_async(path.clone(), cx);
            assert_eq!(
                app.state_for_test().read(cx).loading,
                Some(crate::state::LoadingState::Indeterminate),
                "the overlay starts before the background load"
            );
        });
    })
    .expect("test window remains open");

    cx.run_until_parked();

    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            assert_eq!(
                app.open_tab_ids_for_test(),
                vec!["bounded-raster-doc".to_string(), "multi-doc".to_string()],
                "the background load installs the document"
            );
            assert_eq!(
                app.state_for_test().read(cx).loading,
                None,
                "the overlay clears after the install"
            );
        });
    })
    .expect("test window remains open");
}

/// Progress clamps to the track, non-finite updates are ignored, and a second
/// open cannot replace the overlay that is already live.
#[gpui_kit::test]
fn loading_progress_is_clamped_and_a_second_open_is_refused(cx: &mut gpui_kit::TestAppContext) {
    use crate::state::LoadingState;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, _window, cx| {
        content.update(cx, |app, cx| {
            app.begin_loading(cx);
            app.set_loading_progress(0.42, cx);
            assert_eq!(
                app.state_for_test().read(cx).loading,
                Some(LoadingState::Progress(0.42))
            );
            app.set_loading_progress(1.7, cx);
            assert_eq!(
                app.state_for_test().read(cx).loading,
                Some(LoadingState::Progress(1.0)),
                "progress clamps to the track"
            );
            app.set_loading_progress(f32::NAN, cx);
            assert_eq!(
                app.state_for_test().read(cx).loading,
                Some(LoadingState::Progress(1.0)),
                "a non-finite update is ignored"
            );

            app.open_path_async(directory.path().join("missing.ptz"), cx);
            assert_eq!(
                app.state_for_test().read(cx).loading,
                Some(LoadingState::Progress(1.0)),
                "a second open does not replace the live overlay"
            );
            assert!(
                app.state_for_test()
                    .read(cx)
                    .status_error
                    .as_deref()
                    .is_some_and(|error| error.contains("already loading")),
                "the refused open explains itself"
            );

            app.end_loading(cx);
            assert_eq!(app.state_for_test().read(cx).loading, None);
        });
    })
    .expect("test window remains open");
}
