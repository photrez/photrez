//! Mounted contracts for the paint-colour picker: the tool-rail swatches open
//! it, the SV/hue surfaces paint live, Escape/Cancel revert, Enter/OK commit,
//! the hex field replaces a complete value, and swap exchanges the pair.

use super::canvas_input::{drag_doc, mount_archive_app, pixels, set_tool};
use super::*;
use crate::state::ToolId;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{Point, px};

const OPENING_FG: [u8; 4] = [225, 90, 23, 255];
const OPENING_BG: [u8; 4] = [255, 255, 255, 255];

/// The colour a click at (160, 20) inside the 200x200 SV box must produce:
/// `s = 0.8`, `v = 1 - 0.1 = 0.9`, hue unchanged from the opening colour.
fn sv_click_color(opening: [u8; 4]) -> [u8; 4] {
    let h = crate::palette::rgb_to_hsv(opening).h;
    crate::palette::hsv_to_rgb(crate::palette::Hsv { h, s: 0.8, v: 0.9 })
}

fn read_colors(app: &App, cx: &gpui_kit::App) -> ([u8; 4], [u8; 4], bool) {
    let state = app.state_for_test().read(cx);
    (state.fg_color, state.bg_color, state.color_picker.is_some())
}

fn click_sv_and_check(
    cx: &mut gpui_kit::App,
    window: &mut gpui_kit::Window,
    content: &Entity<App>,
) {
    window.click_at(
        "color-picker-sv",
        Point {
            x: px(160.),
            y: px(20.),
        },
        cx,
    );
    window.render_frame(cx);
    content.update(cx, |app, cx| {
        let (fg, _, open) = read_colors(app, cx);
        assert!(open, "the picker stays open after a surface click");
        assert_eq!(
            fg,
            sv_click_color(OPENING_FG),
            "the SV box paints the fg colour live"
        );
    });
}

/// The rail swatch opens the picker and the SV surface edits the live colour.
#[gpui_kit::test]
fn fg_swatch_opens_the_picker_and_the_sv_box_paints_live(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        assert!(
            window.find("color-picker").visible(),
            "the foreground swatch opens the picker"
        );
        assert!(
            window.find("color-picker-sv").visible()
                && window.find("color-picker-hue").visible()
                && window.find("color-picker-hex").visible(),
            "the SV box, hue strip and hex field are mounted"
        );

        click_sv_and_check(cx, window, &content);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn opening_a_modal_during_color_picker_drag_stops_later_pointer_updates(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        let picker_focus = content.read(cx).picker_focus.clone();
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        let bounds = window.find("color-picker-sv").bounds();
        let at = |x: f32, y: f32| {
            gpui_kit::point(
                bounds.origin.x + px(f32::from(bounds.size.width) * x),
                bounds.origin.y + px(f32::from(bounds.size.height) * y),
            )
        };

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.2, 0.8),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            window.captured_hitbox().is_some(),
            "the color surface owns pointer capture"
        );
        let (after_down, _, picker_open) = content.update(cx, |app, cx| read_colors(app, cx));
        assert!(picker_open, "the picker remains active during the drag");
        assert_ne!(after_down, OPENING_FG, "the press changes the live color");

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                pressed_button: Some(gpui_kit::MouseButton::Left),
                position: at(0.8, 0.2),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let (before_modal, _, _) = content.update(cx, |app, cx| read_colors(app, cx));
        assert_ne!(
            before_modal, after_down,
            "a captured move updates the live color before another modal opens"
        );

        window.press("ctrl-n", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).active_dialog,
            Some(crate::state::DialogId::NewDocument),
            "the global shortcut opens a modal while the picker has capture"
        );
        assert!(
            window.captured_hitbox().is_none(),
            "the modal transition releases color-picker capture"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .color_picker
                .is_some(),
            "opening a modal leaves the picker session active"
        );
        assert!(
            window.try_find("color-picker-sv").is_none(),
            "the active modal owns the visible overlay"
        );

        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: at(0.3, 0.6),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let (after_modal, _, _) = content.update(cx, |app, cx| read_colors(app, cx));
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.3, 0.6),
                click_count: 1,
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert!(
            window.captured_hitbox().is_none(),
            "mouse-up clears pointer capture"
        );
        assert_eq!(
            after_modal, before_modal,
            "a captured picker move must not change color behind a modal"
        );
        window.click("new-doc-width", cx);
        window.render_frame(cx);
        assert_eq!(
            window.find("new-doc-width").focused(),
            Some(true),
            "the modal remains interactive after the picker drag is cancelled"
        );

        window.press("escape", cx);
        window.render_frame(cx);
        assert!(
            window.find("color-picker-sv").visible(),
            "closing the modal restores the still-active picker session"
        );
        assert_eq!(
            window.focused(cx),
            Some(picker_focus),
            "closing the modal restores focus to the picker input"
        );
        let (after_close, _, _) = content.update(cx, |app, cx| read_colors(app, cx));
        assert_eq!(
            after_close, before_modal,
            "closing the modal keeps the last accepted color"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn creating_a_new_document_cancels_a_picker_session_for_the_previous_selection(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        create_text_layer(window, &content, cx);
        content.update(cx, |app, cx| {
            app.state.update(cx, |state, _| state.fg_color = OPENING_FG);
        });
        let previous_doc_id = content
            .read(cx)
            .active_document
            .as_ref()
            .expect("the text document is active")
            .doc_id
            .clone();

        window.click("opt-text-color", cx);
        window.render_frame(cx);
        window.click_at(
            "color-picker-sv",
            Point {
                x: px(160.),
                y: px(20.),
            },
            cx,
        );
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            assert_eq!(
                app.state_for_test().read(cx).selected_text_color,
                Some(sv_click_color([0, 0, 0, 255])),
                "the open picker previews the colour in UI state without writing core history"
            );
            assert_eq!(
                app.state_for_test().read(cx).fg_color,
                OPENING_FG,
                "editing a selected text layer leaves the paint foreground alone"
            );
        });

        window.press("ctrl-n", cx);
        window.render_frame(cx);
        window.click("new-doc-create", cx);
        window.render_frame(cx);
        let picker_visible_after_create = window.try_find("color-picker").is_some();
        let picker_session_after_create = content
            .read(cx)
            .state_for_test()
            .read(cx)
            .color_picker
            .is_some();
        let new_doc_id = content
            .read(cx)
            .active_document
            .as_ref()
            .expect("the new document is active")
            .doc_id
            .clone();
        let canvas_focus = content.read(cx).canvas_focus_handle.clone();
        assert_ne!(new_doc_id, previous_doc_id, "creation activates a new tab");

        window.press("escape", cx);
        window.render_frame(cx);
        let (foreground, _, picker_open) = content.update(cx, |app, cx| read_colors(app, cx));
        assert!(
            !picker_visible_after_create
                && !picker_session_after_create
                && !picker_open
                && foreground == OPENING_FG
                && window.focused(cx) == Some(canvas_focus),
            "creating a document cancels the old selection's picker without applying its rollback to the new document"
        );
    })
    .expect("test window remains open");
}

/// Escape and the Cancel button both restore the colour the picker opened on.
#[gpui_kit::test]
fn escape_and_cancel_restore_the_opening_color(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        click_sv_and_check(cx, window, &content);

        window.press("escape", cx);
        assert!(
            window.try_find("color-picker").is_none(),
            "escape closes the picker"
        );
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(!open);
            assert_eq!(fg, OPENING_FG, "escape restores the opening colour");
        });

        window.click("fg-swatch", cx);
        window.render_frame(cx);
        click_sv_and_check(cx, window, &content);

        window.click("color-picker-cancel", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("color-picker").is_none(),
            "cancel closes the picker"
        );
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(!open);
            assert_eq!(fg, OPENING_FG, "cancel restores the opening colour");
        });
    })
    .expect("test window remains open");
}

/// Enter and OK keep the edited colour and close the picker.
#[gpui_kit::test]
fn enter_and_ok_commit_the_edited_color(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        click_sv_and_check(cx, window, &content);
        window.press("enter", cx);
        assert!(
            window.try_find("color-picker").is_none(),
            "enter closes the picker"
        );
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(!open);
            assert_eq!(
                fg,
                sv_click_color(OPENING_FG),
                "enter keeps the edited colour"
            );
        });

        window.click("fg-swatch", cx);
        window.render_frame(cx);
        click_sv_and_check(cx, window, &content);
        window.click("color-picker-ok", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("color-picker").is_none(),
            "ok closes the picker"
        );
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(!open);
            assert_eq!(fg, sv_click_color(OPENING_FG), "ok keeps the edited colour");
        });
    })
    .expect("test window remains open");
}

/// Typing a hex value replaces the complete value the field opens with.
#[gpui_kit::test]
fn hex_entry_replaces_the_complete_value_and_commits(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);

        window.input("00FF00", cx);
        window.press("enter", cx);
        assert!(
            window.try_find("color-picker").is_none(),
            "a parsed hex value commits on enter"
        );
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(!open);
            assert_eq!(
                fg,
                [0, 255, 0, 255],
                "the typed hex becomes the paint colour"
            );
        });
    })
    .expect("test window remains open");
}

/// An unparsable hex value keeps the picker open instead of committing junk.
#[gpui_kit::test]
fn incomplete_hex_keeps_the_picker_open(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);

        window.input("ff", cx);
        window.press("enter", cx);
        assert!(
            window.find("color-picker").visible(),
            "an incomplete hex value keeps the picker open"
        );
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(open);
            assert_eq!(
                fg, OPENING_FG,
                "an unparsed hex value never changes the colour"
            );
        });
    })
    .expect("test window remains open");
}

/// The swap control exchanges the foreground and background swatches.
#[gpui_kit::test]
fn swap_button_exchanges_the_pair(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        // The swap control is the rail's hover micro-button, hidden at rest.
        window.hover("fg-swatch", cx);
        window.render_frame(cx);
        assert!(
            window.find("swap-colors").visible(),
            "the swap control appears on swatch hover"
        );
        window.click("swap-colors", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let (fg, bg, _) = read_colors(app, cx);
            assert_eq!(fg, OPENING_BG);
            assert_eq!(bg, OPENING_FG);
        });
    })
    .expect("test window remains open");
}

/// The background swatch edits only the background colour.
#[gpui_kit::test]
fn bg_swatch_edits_only_the_background(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        // The background swatch sits under the foreground one; its exposed
        // corner is what a pointer can actually reach.
        window.click_at(
            "bg-swatch",
            Point {
                x: px(20.),
                y: px(20.),
            },
            cx,
        );
        window.render_frame(cx);
        assert!(
            window.find("color-picker").visible(),
            "the background swatch opens the picker"
        );

        window.click_at(
            "color-picker-sv",
            Point {
                x: px(160.),
                y: px(20.),
            },
            cx,
        );
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let (fg, bg, open) = read_colors(app, cx);
            assert!(open);
            assert_eq!(
                fg, OPENING_FG,
                "the background swatch leaves the fg colour alone"
            );
            assert_eq!(
                bg,
                sv_click_color(OPENING_BG),
                "the SV box paints the bg colour"
            );
        });

        window.click("color-picker-cancel", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let (fg, bg, _) = read_colors(app, cx);
            assert_eq!(fg, OPENING_FG);
            assert_eq!(bg, OPENING_BG, "cancel restores the opening background");
        });
    })
    .expect("test window remains open");
}

/// Places and commits a text layer through the production text tool, leaving
/// it selected (edit mode).
fn create_text_layer(window: &mut gpui_kit::Window, content: &Entity<App>, cx: &mut gpui_kit::App) {
    let (w, h, _) = pixels(content, cx);
    drag_doc(window, (w, h), (0.5, 0.5), (0.5, 0.5), cx);
    window.press("a", cx);
    content.update(cx, |app, cx| {
        let _ = app.commit_text_edit(cx);
    });
    window.render_frame(cx);
}

/// With a text layer selected the swatch shows and edits that layer's colour,
/// and Cancel restores it. The paint foreground is untouched.
#[gpui_kit::test]
fn text_swatch_opens_the_picker_and_edits_the_selected_layer(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        create_text_layer(window, &content, cx);

        content.update(cx, |app, cx| {
            let state = app.state_for_test().read(cx);
            assert_eq!(
                state.selected_layer_type.as_deref(),
                Some("text"),
                "the committed text layer is the selection"
            );
            assert_eq!(
                state.selected_text_color,
                Some([0, 0, 0, 255]),
                "edit mode projects the selected layer's colour"
            );
        });

        window.click("opt-text-color", cx);
        window.render_frame(cx);
        assert!(
            window.find("color-picker").visible(),
            "the text swatch opens the picker"
        );

        click_sv_and_check_text_layer(window, &content, cx);

        window.click("color-picker-cancel", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let data = app.text_layer_data_for_test().expect("text data exists");
            assert_eq!(
                data.color, "#000000",
                "cancel leaves the layer colour untouched"
            );
            assert_eq!(
                app.state_for_test().read(cx).selected_text_color,
                Some([0, 0, 0, 255]),
                "cancel restores the previewed swatch colour"
            );
            let (fg, _, _) = read_colors(app, cx);
            assert_eq!(fg, [0, 0, 0, 255], "cancel leaves the paint colour alone");
        });

        window.click("opt-text-color", cx);
        window.render_frame(cx);
        click_sv_and_check_text_layer(window, &content, cx);
        window.click("color-picker-ok", cx);
        window.render_frame(cx);
        let picked = crate::palette::to_hex(sv_click_color([0, 0, 0, 255]));
        content.update(cx, |app, cx| {
            let data = app.text_layer_data_for_test().expect("text data exists");
            assert_eq!(data.color, picked, "OK commits the layer colour");
            assert_eq!(
                read_colors(app, cx).0,
                [0, 0, 0, 255],
                "edit mode leaves the paint colour alone"
            );
        });
    })
    .expect("test window remains open");
}

fn click_sv_and_check_text_layer(
    window: &mut gpui_kit::Window,
    content: &Entity<App>,
    cx: &mut gpui_kit::App,
) {
    window.click_at(
        "color-picker-sv",
        Point {
            x: px(160.),
            y: px(20.),
        },
        cx,
    );
    window.render_frame(cx);
    content.update(cx, |app, cx| {
        assert!(read_colors(app, cx).2, "the picker stays open");
        assert_eq!(
            app.state_for_test().read(cx).selected_text_color,
            Some(sv_click_color([0, 0, 0, 255])),
            "the picker previews the layer colour before OK"
        );
        let data = app.text_layer_data_for_test().expect("text data exists");
        assert_eq!(
            data.color, "#000000",
            "preview does not mutate core history before OK"
        );
    });
}

/// Without a text layer the same swatch follows the resting layout: it shows the
/// paint foreground, carries its tooltip, and paints that colour.
#[gpui_kit::test]
fn text_swatch_paints_the_foreground_in_draw_mode(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    let _ = cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            assert!(
                app.state_for_test().read(cx).selected_text_color.is_none(),
                "draw mode has no text-layer colour"
            );
        });

        window.hover("opt-text-color", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("opt-text-color-tooltip").is_none(),
            "the text-color tooltip waits out the hover delay"
        );
    });
    settle_tooltip(cx, window, |window, _cx| {
        assert!(
            window.try_find("opt-text-color-tooltip").is_some(),
            "the text swatch carries its text-color tooltip"
        );
    });
    cx.update_window(window.into(), |_, window, cx| {
        window.hover("canvas-hitbox", cx);
        window.render_frame(cx);

        window.click("opt-text-color", cx);
        window.render_frame(cx);
        assert!(
            window.find("color-picker").visible(),
            "draw mode opens the same picker"
        );
        window.click_at(
            "color-picker-sv",
            Point {
                x: px(160.),
                y: px(20.),
            },
            cx,
        );
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            assert_eq!(
                read_colors(app, cx).0,
                sv_click_color([0, 0, 0, 255]),
                "draw mode paints the foreground"
            );
            assert!(
                app.text_layer_data_for_test().is_none(),
                "draw mode creates no text layer"
            );
        });

        window.click("color-picker-cancel", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            assert_eq!(
                read_colors(app, cx).0,
                [0, 0, 0, 255],
                "cancel restores the opening foreground"
            );
        });
    })
    .expect("test window remains open");
}

/// A click outside the panel keeps the non-modal picker open; Cancel reverts and closes it.
#[gpui_kit::test]
fn outside_click_keeps_picker_open_until_explicit_close(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        click_sv_and_check(cx, window, &content);
        let picked = content.update(cx, |app, cx| read_colors(app, cx).0);

        window.click_at(
            "color-picker-layer",
            Point {
                x: px(40.),
                y: px(700.),
            },
            cx,
        );
        window.render_frame(cx);
        assert!(
            window.find("color-picker").visible(),
            "a click outside the panel keeps the non-modal picker open"
        );
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(open);
            assert_eq!(fg, picked, "outside click does not revert the live pick");
        });

        window.click("color-picker-cancel", cx);
        window.render_frame(cx);
        assert!(
            window.try_find("color-picker").is_none(),
            "Cancel closes the picker"
        );
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(!open);
            assert_eq!(fg, OPENING_FG, "Cancel restores the opening colour");
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn shape_fill_swatch_opens_the_picker_and_edits_the_selected_shape(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        content.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("blank document");
        });
        set_tool(&content, cx, ToolId::Shape, 1.0);
        window.render_frame(cx);
        drag_doc(window, (200, 150), (10.0, 10.0), (80.0, 80.0), cx);
        window.render_frame(cx);
        window.click("opt-fill-popover", cx);
        window.render_frame(cx);
        window.click("opt-fill-color", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let state = app.state_for_test();
            let session = state.read(cx).color_picker.clone().expect("picker opens");
            assert_eq!(session.target, crate::state::ColorTarget::ShapeFill);
        });
        window.input("00FF00", cx);
        window.press("enter", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let state = app.state_for_test();
            assert_eq!(
                state.read(cx).fg_color,
                [0, 255, 0, 255],
                "setFillColor always follows the paint foreground"
            );
        });
        let fill = {
            let app = content.read(cx);
            let doc_id = app
                .active_document
                .as_ref()
                .expect("active document")
                .doc_id
                .clone();
            let snapshot = app
                .sessions
                .get(&doc_id)
                .expect("active session")
                .loaded_document()
                .content_snapshot();
            snapshot
                .layers
                .iter()
                .find(|layer| layer.name == "Shape")
                .and_then(|layer| layer.shape_params.as_ref())
                .map(|params| params.fill.color.clone())
                .unwrap_or_else(|| {
                    panic!(
                        "the drawn shape carries params: {:?}",
                        snapshot
                            .layers
                            .iter()
                            .map(|layer| (layer.name.clone(), layer.layer_type.clone()))
                            .collect::<Vec<_>>()
                    )
                })
        };
        assert_eq!(
            fill, "#00FF00",
            "the selected shape's fill colour follows the picker"
        );
    })
    .expect("test window remains open");
}

/// The channel disposition of the picker, proven with live input: a surface
/// edit (the swatch changing) rewrites the hex field and the HSB/RGB readouts,
/// while typed entry only rewrites the hex buffer - the readouts and the live
/// paint colour stay where the surface left them until the commit applies
/// the typed value.
#[gpui_kit::test]
fn swatch_edits_rewrite_the_channels_and_typed_hex_only_moves_the_hex_field(
    cx: &mut gpui_kit::TestAppContext,
) {
    use crate::palette::{hsv_to_rgb, rgb_to_hsv, to_hex};

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    let read_session = |content: &Entity<App>, cx: &gpui_kit::App| {
        content
            .read(cx)
            .state_for_test()
            .read(cx)
            .color_picker
            .clone()
            .expect("the picker stays open")
    };

    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        let opening = read_session(&content, cx);
        assert_eq!(
            opening.hex,
            to_hex(OPENING_FG),
            "the hex field opens with the live colour"
        );
        assert_eq!(
            opening.hsv,
            rgb_to_hsv(OPENING_FG),
            "the HSB/RGB readouts open on the live colour"
        );

        // A surface edit changes the swatch; every channel follows it.
        click_sv_and_check(cx, window, &content);
        let picked = sv_click_color(OPENING_FG);
        let after_surface = read_session(&content, cx);
        assert_eq!(
            after_surface.hex,
            to_hex(picked),
            "the hex field follows the swatch"
        );
        assert_eq!(
            hsv_to_rgb(after_surface.hsv),
            picked,
            "the HSB/RGB readouts follow the swatch"
        );

        // Re-focus Hex after the swatch click; typing updates only the buffer until commit.
        window.click("color-picker-hex", cx);
        window.render_frame(cx);
        window.input("00FF00", cx);
        let after_entry = read_session(&content, cx);
        assert_eq!(
            after_entry.hex, "00FF00",
            "the typed digits replace the complete hex value"
        );
        assert_eq!(
            hsv_to_rgb(after_entry.hsv),
            picked,
            "typing leaves the HSB/RGB readouts where the surface left them"
        );
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(open, "typing keeps the picker open");
            assert_eq!(
                fg, picked,
                "typing does not retarget the live colour before the commit"
            );
        });

        // The commit applies the typed value - the only path from the field
        // to the paint colour.
        window.press("enter", cx);
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(!open, "the commit closes the picker");
            assert_eq!(fg, [0, 255, 0, 255], "the typed hex becomes the colour");
        });
    })
    .expect("test window remains open");
}

/// Canvas sampling while the Color Picker is open updates the session live and lets Cancel revert.
#[gpui_kit::test]
fn eyedropper_sample_click_while_the_picker_is_open(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_archive_app(
        cx,
        &directory,
        super::commands::multi_layer_archive_with(false),
    );

    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Brush, 1.0);
        window.render_frame(cx);
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        assert!(
            window.find("color-picker").visible(),
            "the picker is open before the sample"
        );
        content.update(cx, |app, cx| {
            let (fg, _, _) = read_colors(app, cx);
            assert_eq!(fg, [0, 0, 0, 255], "the picker opens on the black fg");
            assert_eq!(
                app.canvas_cursor_policy(cx),
                crate::input_policy::CursorPolicy::Crosshair,
                "open color picker overrides canvas cursor to Eyedropper/Crosshair"
            );
        });

        // Pixel (0,0) of the two-layer fixture is blue on the composite.
        drag_doc(window, (2, 1), (0.5, 0.5), (0.5, 0.5), cx);
        assert!(
            window.find("color-picker").visible(),
            "a canvas sample keeps the non-modal picker open"
        );
        content.update(cx, |app, cx| {
            let state = app.state_for_test().read(cx);
            let session = state.color_picker.as_ref().expect("picker stays open");
            assert_eq!(state.fg_color, [0, 0, 255, 255]);
            assert_eq!(session.hex.as_str(), "#0000FF");
            assert_eq!(session.channels[5].as_str(), "255");
        });

        // Cancel still reverts to session.original.
        window.click("color-picker-cancel", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(!open);
            assert_eq!(fg, [0, 0, 0, 255], "Cancel reverts to session.original");
        });
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn color_picker_editable_hsb_rgb_channels_clamp_step_tab_and_sync(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);

    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);

        // Starting fg is #E15A17 ([225, 90, 23, 255]). Click R field and type 300 -> clamped to 255.
        window.click("color-picker-r", cx);
        window.render_frame(cx);
        for key in ["3", "0", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let state = app.state_for_test().read(cx);
            let session = state.color_picker.as_ref().expect("picker open");
            assert_eq!(session.channels[3].as_str(), "255", "R clamps to 255");
            assert_eq!(session.hex.as_str(), "#FF5A17", "Hex syncs from R");
            assert_eq!(state.fg_color, [255, 90, 23, 255], "live preview updates");
        });

        // Shift+Down steps R by -10 (255 -> 245), Down steps by -1 (245 -> 244).
        window.press("shift-down", cx);
        window.press("down", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let session = app
                .state_for_test()
                .read(cx)
                .color_picker
                .as_ref()
                .expect("picker open");
            assert_eq!(session.channels[3].as_str(), "244");
            assert_eq!(session.hex.as_str(), "#F45A17");
        });

        // Tab moves from R -> G; typing 128 updates G and Hex.
        window.press("tab", cx);
        window.render_frame(cx);
        for key in ["1", "2", "8"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let session = app
                .state_for_test()
                .read(cx)
                .color_picker
                .as_ref()
                .expect("picker open");
            assert_eq!(
                session.active_field,
                Some(crate::state::ColorPickerField::G)
            );
            assert_eq!(session.channels[4].as_str(), "128");
            assert_eq!(session.hex.as_str(), "#F48017");
        });

        // Click H field and type 120 -> hue 120 updates RGB (green becomes dominant) and Hex.
        window.click("color-picker-h", cx);
        window.render_frame(cx);
        for key in ["1", "2", "0"] {
            window.press(key, cx);
        }
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let session = app
                .state_for_test()
                .read(cx)
                .color_picker
                .as_ref()
                .expect("picker open");
            assert_eq!(session.channels[0].as_str(), "120");
            assert_eq!(session.channels[4].as_str(), "244");
        });

        // Enter commits the edited colour.
        window.press("enter", cx);
        window.render_frame(cx);
        content.update(cx, |app, cx| {
            let (fg, _, open) = read_colors(app, cx);
            assert!(!open);
            assert_eq!(fg[1], 244);
            assert_eq!(fg[0], fg[2]);
        });
    })
    .expect("test window remains open");
}

/// The picker is an input surface: a promoted chord must not edit the layer.
#[gpui_kit::test]
fn ctrl_j_stands_down_while_the_color_picker_is_open(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        assert!(window.find("color-picker").visible());
        let before = content.read(cx).state_for_test().read(cx).layers.len();
        window.press("ctrl-j", cx);
        window.render_frame(cx);
        assert_eq!(
            content.read(cx).state_for_test().read(cx).layers.len(),
            before,
            "the picker owns the keys, so Ctrl+J does not duplicate"
        );
    })
    .expect("test window remains open");
}

/// The picker's titlebar drags the panel instead of pinning it.
#[gpui_kit::test]
fn the_color_picker_header_drags_the_panel(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        let before = window.find("color-picker").bounds();
        let start = gpui_kit::point(before.origin.x + px(200.0), before.origin.y + px(20.0));
        let end = gpui_kit::point(start.x + px(40.0), start.y + px(30.0));
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: end,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let after = window.find("color-picker").bounds();
        assert!(
            f32::from(after.origin.x) > f32::from(before.origin.x) + 30.0,
            "the panel moved right: {:?} -> {:?}",
            before.origin,
            after.origin
        );
        assert!(
            f32::from(after.origin.y) > f32::from(before.origin.y) + 20.0,
            "the panel moved down"
        );

        // A further move outside the panel's previous bounds keeps dragging.
        let far = gpui_kit::point(before.origin.x + px(20.0), before.origin.y + px(600.0));
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: far,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let outside = window.find("color-picker").bounds();
        assert!(
            f32::from(outside.origin.y) > f32::from(after.origin.y) + 100.0,
            "a move outside the panel keeps the drag: {:?} -> {:?}",
            after.origin,
            outside.origin
        );
        assert!(
            f32::from(outside.origin.x) < f32::from(after.origin.x),
            "the horizontal delta follows too"
        );
        assert!(
            content
                .read(cx)
                .state_for_test()
                .read(cx)
                .color_picker
                .is_some(),
            "dragging does not close the picker"
        );
    })
    .expect("test window remains open");
}

/// An overshooting header drag leaves the picker on screen, and the stored
/// offset is clamped so turning back moves the panel immediately.
#[gpui_kit::test]
fn the_color_picker_drag_is_clamped_without_a_dead_zone(cx: &mut gpui_kit::TestAppContext) {
    let directory = TestDirectory::new();
    let (window, _content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        let viewport = window.viewport_size();
        let before = window.find("color-picker").bounds();
        let start = gpui_kit::point(before.origin.x + px(200.0), before.origin.y + px(20.0));
        let overshoot = gpui_kit::point(start.x - px(2000.0), start.y - px(2000.0));
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: start,
                ..Default::default()
            }),
            cx,
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: overshoot,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let clamped = window.find("color-picker").bounds();
        let left = f32::from(clamped.origin.x);
        let top = f32::from(clamped.origin.y);
        assert!(
            left >= 0.0 && top >= 0.0,
            "panel parked off screen: {clamped:?}"
        );
        assert!(
            left <= (f32::from(viewport.width) - 64.0).max(0.0),
            "panel left its 64px visible strip: {clamped:?}"
        );
        assert!(
            top <= (f32::from(viewport.height) - 40.0).max(0.0),
            "panel left its 40px visible strip: {clamped:?}"
        );

        let back = gpui_kit::point(overshoot.x + px(30.0), overshoot.y + px(30.0));
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                position: back,
                pressed_button: Some(gpui_kit::MouseButton::Left),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        let after = window.find("color-picker").bounds();
        assert_eq!(
            f32::from(after.origin.x),
            left + 30.0,
            "turning back moves the panel with no dead zone"
        );
        assert_eq!(f32::from(after.origin.y), top + 30.0);
    })
    .expect("test window remains open");
}

/// D typed into the hex field edits the value; the Canvas shortcut never fires.
#[gpui_kit::test]
fn d_inside_the_hex_field_edits_instead_of_resetting_the_colours(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        window.click("fg-swatch", cx);
        window.render_frame(cx);
        let opening = content.read(cx).state_for_test().read(cx).fg_color;
        window.press("d", cx);
        window.render_frame(cx);
        let state = content.read(cx).state_for_test().read(cx);
        assert_eq!(
            state.fg_color, opening,
            "D in the hex field leaves the paint colour alone"
        );
        assert_eq!(
            state
                .color_picker
                .as_ref()
                .map(|picker| picker.hex.as_str()),
            Some("d"),
            "the letter joins the hex buffer"
        );
    })
    .expect("test window remains open");
}

/// A drag previews the Text colour; the release commits exactly one entry.
#[gpui_kit::test]
fn a_text_color_drag_adds_one_history_entry_on_release(cx: &mut gpui_kit::TestAppContext) {
    use super::canvas_input::history_cursor;

    let directory = TestDirectory::new();
    let (window, content, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        set_tool(&content, cx, ToolId::Text, 1.0);
        window.render_frame(cx);
        create_text_layer(window, &content, cx);
        window.click("opt-text-color", cx);
        window.render_frame(cx);

        let before = history_cursor(&content, cx);
        let bounds = window.find("color-picker-sv").bounds();
        let at = |fx: f32, fy: f32| {
            gpui_kit::point(
                bounds.origin.x + bounds.size.width * fx,
                bounds.origin.y + bounds.size.height * fy,
            )
        };
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.2, 0.2),
                ..Default::default()
            }),
            cx,
        );
        for step in 1..=5 {
            let _ = window.dispatch_event(
                gpui_kit::PlatformInput::MouseMove(gpui_kit::MouseMoveEvent {
                    position: at(0.2 + 0.1 * step as f32, 0.2),
                    pressed_button: Some(gpui_kit::MouseButton::Left),
                    ..Default::default()
                }),
                cx,
            );
            window.render_frame(cx);
        }
        assert_eq!(
            history_cursor(&content, cx),
            before,
            "moves only preview; core history stays untouched"
        );
        let _ = window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: at(0.7, 0.2),
                ..Default::default()
            }),
            cx,
        );
        window.render_frame(cx);
        assert_eq!(
            history_cursor(&content, cx),
            before,
            "releasing a drag keeps preview live without committing before OK"
        );
        window.click("color-picker-ok", cx);
        window.render_frame(cx);
        assert_eq!(
            history_cursor(&content, cx),
            before + 1,
            "confirming OK commits the colour change once"
        );
    })
    .expect("test window remains open");
}
