use super::*;
use crate::app::tests::canvas_input::{
    drag_doc, layer_rows, page, select_layer, set_tool, window_point,
};
use crate::input_policy::CursorPolicy;
use crate::state::{DialogId, ToolId};
use gpui_kit::{
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput,
    Point, ScrollDelta, point, px,
};
use photrez_core::document::content::{BasicAdjustment, BlendMode, LayerType, Transform2D};
use photrez_core::protocol::Command;

struct TestRasterSpec<'a> {
    id: &'a str,
    name: &'a str,
    size: (u32, u32),
    pos: (f64, f64),
    rgba: [u8; 4],
    adjustment: Option<BasicAdjustment>,
    locks: (bool, Option<bool>, Option<bool>, Option<bool>),
}

fn dispatch(window: &mut gpui_kit::Window, event: PlatformInput, cx: &mut gpui_kit::App) {
    let _ = window.dispatch_event(event, cx);
}

fn mouse_down(
    window: &mut gpui_kit::Window,
    position: Point<Pixels>,
    modifiers: Modifiers,
    cx: &mut gpui_kit::App,
) {
    dispatch(
        window,
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            ..Default::default()
        }),
        cx,
    );
}

fn mouse_move(
    window: &mut gpui_kit::Window,
    position: Point<Pixels>,
    modifiers: Modifiers,
    cx: &mut gpui_kit::App,
) {
    dispatch(
        window,
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: Some(MouseButton::Left),
            modifiers,
        }),
        cx,
    );
}

fn mouse_up(
    window: &mut gpui_kit::Window,
    position: Point<Pixels>,
    modifiers: Modifiers,
    cx: &mut gpui_kit::App,
) {
    dispatch(
        window,
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers,
            ..Default::default()
        }),
        cx,
    );
}

fn doc_history_cursor(app: &Entity<App>, cx: &gpui_kit::App, doc_id: &str) -> usize {
    app.read(cx)
        .sessions
        .get(doc_id)
        .expect("document is open")
        .loaded_document()
        .document
        .history_cursor()
}

fn add_colored_raster_layer(
    app: &Entity<App>,
    doc_id: &str,
    spec: TestRasterSpec<'_>,
    cx: &mut gpui_kit::App,
) {
    let pixels = spec
        .rgba
        .repeat(spec.size.0 as usize * spec.size.1 as usize);
    app.update(cx, |app, cx| {
        app.seed_layer(doc_id, spec.id, spec.size.0, spec.size.1, pixels)
            .expect("seed raster");
        app.apply_core_command(
            doc_id,
            Command::AddLayerWithState {
                id: spec.id.to_string(),
                name: spec.name.to_string(),
                width: f64::from(spec.size.0),
                height: f64::from(spec.size.1),
                index: 0,
                transform: Transform2D {
                    x: spec.pos.0,
                    y: spec.pos.1,
                    scale_x: 1.0,
                    scale_y: 1.0,
                    rotation: 0.0,
                    flip_h: false,
                    flip_v: false,
                },
                opacity: 0.85,
                blend_mode: BlendMode::Multiply,
                visible: true,
                locked: spec.locks.0,
                layer_type: Some(LayerType::Raster),
                shape_params: None,
                text_data: None,
                basic_adjustment: spec.adjustment,
                lock_transparency: spec.locks.1,
                lock_position: spec.locks.2,
                lock_rotation: spec.locks.3,
                mask: None,
                clipping_mask: None,
            },
            true,
            cx,
        )
        .expect("add raster layer");
    });
}

#[gpui_kit::test]
fn move_drag_from_canvas_to_tab_reverts_source_and_copies_full_state(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, app, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        app.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("doc A");
        });
        let doc_a = app
            .read(cx)
            .active_document_id_for_test()
            .expect("doc A id");
        let adj = BasicAdjustment {
            brightness: 20.0,
            contrast: 15.0,
            saturation: -5.0,
        };
        add_colored_raster_layer(
            &app,
            &doc_a,
            TestRasterSpec {
                id: "hero",
                name: "Hero",
                size: (40, 30),
                pos: (60.0, 50.0),
                rgba: [220, 40, 60, 255],
                adjustment: Some(adj.clone()),
                locks: (false, Some(true), None, Some(true)),
            },
            cx,
        );
        app.update(cx, |app, cx| {
            app.create_document(300, 200, cx).expect("doc B");
            app.activate_document(&doc_a, cx).expect("return to doc A");
        });
        let doc_b = app
            .read(cx)
            .open_tab_ids_for_test()
            .last()
            .cloned()
            .expect("doc B id");
        set_tool(&app, cx, ToolId::Move, 1.0);
        window.render_frame(cx);

        let rows = layer_rows(&app, cx).0;
        let hero_row = rows
            .iter()
            .find(|row| row.core_id.as_deref() == Some("hero"))
            .expect("hero row")
            .id;
        select_layer(&app, cx, hero_row);
        window.render_frame(cx);

        let source_cursor_before = doc_history_cursor(&app, cx, &doc_a);
        let target_cursor_before = doc_history_cursor(&app, cx, &doc_b);
        let source_layer_before = content(&app, cx, &doc_a)
            .layers
            .into_iter()
            .find(|layer| layer.id == "hero")
            .expect("hero exists");

        let (bounds, placement) = page(window, (200, 150));
        let start = window_point(bounds, placement, (200, 150), 80.0, 65.0);
        let mid = window_point(bounds, placement, (200, 150), 110.0, 85.0);
        let tab_b = window
            .find(format!("document-tab-{doc_b}"))
            .bounds()
            .center();

        mouse_down(window, start, Modifiers::default(), cx);
        mouse_move(window, mid, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(
            app.read(cx).transform_drag_for_test().is_some(),
            "in-canvas move starts normal transform drag"
        );

        mouse_move(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(
            app.read(cx).transform_drag_for_test().is_none(),
            "entering tab B reverts and cancels source transform drag"
        );
        assert!(
            app.read(cx).has_canvas_cross_doc_drag(),
            "cross-doc drag activates on tab B entry"
        );
        assert!(app.read(cx).state_for_test().read(cx).layer_drag_active);
        assert_eq!(
            app.read(cx)
                .state_for_test()
                .read(cx)
                .layer_drag_hover_tab
                .as_deref(),
            Some(doc_b.as_str())
        );
        assert_eq!(
            app.read(cx).state_for_test().read(cx).hud,
            None,
            "move HUD clears when promoted to cross-doc drag"
        );
        assert_eq!(
            app.update(cx, |app, cx| app.canvas_cursor_policy(cx)),
            CursorPolicy::Cloning,
            "cross-doc drag shows Cloning cursor"
        );

        // Even with Alt held on release, canvas cross-doc drag stays Copy-only.
        mouse_up(window, tab_b, Modifiers::alt(), cx);
        window.render_frame(cx);

        assert!(!app.read(cx).has_canvas_cross_doc_drag());
        assert!(!app.read(cx).state_for_test().read(cx).layer_drag_active);
        assert_eq!(
            app.read(cx).state_for_test().read(cx).layer_drag_hover_tab,
            None
        );

        let source_layer_after = content(&app, cx, &doc_a)
            .layers
            .into_iter()
            .find(|layer| layer.id == "hero")
            .expect("hero preserved in source");
        assert_eq!(source_layer_after.transform, source_layer_before.transform);
        assert_eq!(doc_history_cursor(&app, cx, &doc_a), source_cursor_before);

        assert_eq!(
            doc_history_cursor(&app, cx, &doc_b),
            target_cursor_before + 1
        );
        let target_layers = content(&app, cx, &doc_b).layers;
        assert_eq!(target_layers.len(), 2);
        let copied = &target_layers[0];
        assert_eq!(copied.name, "Hero");
        assert_eq!(copied.basic_adjustment, Some(adj));
        assert_eq!(copied.has_adjustments, Some(true));
        assert_eq!(copied.lock_transparency, Some(true));
        assert_eq!(copied.lock_rotation, Some(true));
        assert_eq!(copied.transform.x, (300.0 - 40.0) / 2.0);
        assert_eq!(copied.transform.y, (200.0 - 30.0) / 2.0);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn background_and_locked_layers_copy_to_tab_but_stay_noop_inside_source_doc(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, app, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        app.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("doc A");
            app.create_document(300, 200, cx).expect("doc B");
        });
        let tabs = app.read(cx).open_tab_ids_for_test();
        let doc_a = tabs[tabs.len() - 2].clone();
        let doc_b = tabs[tabs.len() - 1].clone();
        app.update(cx, |app, cx| {
            app.activate_document(&doc_a, cx).expect("activate doc A");
        });
        set_tool(&app, cx, ToolId::Move, 1.0);
        window.render_frame(cx);

        // Dragging Background inside Doc A remains a strict no-op.
        let bg_before = content(&app, cx, &doc_a).layers[0].transform.clone();
        let src_cursor = doc_history_cursor(&app, cx, &doc_a);
        drag_doc(window, (200, 150), (100.0, 75.0), (140.0, 100.0), cx);
        assert_eq!(content(&app, cx, &doc_a).layers[0].transform, bg_before);
        assert_eq!(doc_history_cursor(&app, cx, &doc_a), src_cursor);
        assert!(!app.read(cx).state_for_test().read(cx).layer_drag_active);

        // Dragging Background from Canvas A onto Tab B copies it as a normal unlocked layer.
        let (bounds, placement) = page(window, (200, 150));
        let start = window_point(bounds, placement, (200, 150), 100.0, 75.0);
        let tab_b = window
            .find(format!("document-tab-{doc_b}"))
            .bounds()
            .center();
        mouse_down(window, start, Modifiers::default(), cx);
        mouse_move(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(app.read(cx).has_canvas_cross_doc_drag());
        mouse_up(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);

        assert_eq!(doc_history_cursor(&app, cx, &doc_a), src_cursor);
        let b_layers = content(&app, cx, &doc_b).layers;
        assert_eq!(b_layers.len(), 2);
        assert_eq!(b_layers[0].is_background, None);
        assert!(!b_layers[0].locked);
        assert_eq!(b_layers[0].lock_position, None);
        assert_eq!(b_layers[0].lock_rotation, None);

        // Add a locked layer in Doc A: in-doc drag is a no-op, drag to Tab B copies it.
        add_colored_raster_layer(
            &app,
            &doc_a,
            TestRasterSpec {
                id: "locked-box",
                name: "Locked Box",
                size: (40, 40),
                pos: (30.0, 30.0),
                rgba: [40, 120, 220, 255],
                adjustment: None,
                locks: (true, None, None, None),
            },
            cx,
        );
        window.render_frame(cx);
        let src_cursor_2 = doc_history_cursor(&app, cx, &doc_a);
        let locked_before = content(&app, cx, &doc_a)
            .layers
            .into_iter()
            .find(|layer| layer.id == "locked-box")
            .expect("locked box")
            .transform;
        drag_doc(window, (200, 150), (50.0, 50.0), (80.0, 80.0), cx);
        assert_eq!(
            content(&app, cx, &doc_a)
                .layers
                .into_iter()
                .find(|layer| layer.id == "locked-box")
                .expect("locked box")
                .transform,
            locked_before
        );
        assert_eq!(doc_history_cursor(&app, cx, &doc_a), src_cursor_2);

        let locked_start = window_point(bounds, placement, (200, 150), 50.0, 50.0);
        mouse_down(window, locked_start, Modifiers::default(), cx);
        mouse_move(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(app.read(cx).has_canvas_cross_doc_drag());
        mouse_up(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);

        assert_eq!(doc_history_cursor(&app, cx, &doc_a), src_cursor_2);
        let b_layers = content(&app, cx, &doc_b).layers;
        assert_eq!(b_layers.len(), 3);
        assert_eq!(b_layers[0].name, "Locked Box");
        assert!(b_layers[0].locked);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn canvas_to_tab_to_canvas_multi_layer_drop_places_at_point_and_shift_centers(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, app, _source) = mount_fixture_app(cx, &directory);
    let (doc_a, doc_b, tab_b) = cx
        .update_window(window.into(), |_, window, cx| {
            app.update(cx, |app, cx| {
                app.create_document(200, 150, cx).expect("doc A");
            });
            let doc_a = app.read(cx).active_document_id_for_test().expect("doc A");
            add_colored_raster_layer(
                &app,
                &doc_a,
                TestRasterSpec {
                    id: "first",
                    name: "First",
                    size: (20, 20),
                    pos: (20.0, 30.0),
                    rgba: [200, 40, 40, 255],
                    adjustment: None,
                    locks: (false, None, None, None),
                },
                cx,
            );
            add_colored_raster_layer(
                &app,
                &doc_a,
                TestRasterSpec {
                    id: "second",
                    name: "Second",
                    size: (20, 20),
                    pos: (60.0, 50.0),
                    rgba: [40, 200, 40, 255],
                    adjustment: None,
                    locks: (false, None, None, None),
                },
                cx,
            );
            app.update(cx, |app, cx| {
                app.create_document(400, 300, cx).expect("doc B");
                app.activate_document(&doc_a, cx).expect("activate doc A");
            });
            let doc_b = app
                .read(cx)
                .open_tab_ids_for_test()
                .last()
                .cloned()
                .expect("doc B");
            set_tool(&app, cx, ToolId::Move, 1.0);
            window.render_frame(cx);

            let rows = layer_rows(&app, cx).0;
            let first_row = rows
                .iter()
                .find(|row| row.core_id.as_deref() == Some("first"))
                .expect("first row")
                .id;
            let second_row = rows
                .iter()
                .find(|row| row.core_id.as_deref() == Some("second"))
                .expect("second row")
                .id;
            app.update(cx, |app, cx| {
                app.state_for_test().update(cx, |state, _| {
                    state.selected_layers = vec![first_row, second_row];
                    state.selected_layer = second_row;
                });
                app.project_layers(cx);
            });
            window.render_frame(cx);

            let (bounds, placement) = page(window, (200, 150));
            let start = window_point(bounds, placement, (200, 150), 70.0, 60.0);
            let tab_b = window
                .find(format!("document-tab-{doc_b}"))
                .bounds()
                .center();

            mouse_down(window, start, Modifiers::default(), cx);
            mouse_move(window, tab_b, Modifiers::default(), cx);
            window.render_frame(cx);
            assert!(app.read(cx).has_canvas_cross_doc_drag());
            assert!(window.captured_hitbox().is_some());
            (doc_a, doc_b, tab_b)
        })
        .expect("test window remains open");

    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(600));
    cx.run_until_parked();

    let (target_b_drop, drop_doc_coords) = cx
        .update_window(window.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(
                app.read(cx).active_document_id_for_test().as_deref(),
                Some(doc_b.as_str()),
                "500ms hover switches active document to Doc B"
            );
            assert!(
                app.read(cx).has_canvas_cross_doc_drag(),
                "cross-doc drag survives activate_document"
            );
            assert!(
                window.captured_hitbox().is_some(),
                "pointer capture survives document switch"
            );

            let (bounds_b, placement_b) = page(window, (400, 300));
            let drop_doc_coords = (120.0_f64, 90.0_f64);
            let target_b_drop = window_point(
                bounds_b,
                placement_b,
                (400, 300),
                drop_doc_coords.0 as f32,
                drop_doc_coords.1 as f32,
            );
            mouse_move(window, target_b_drop, Modifiers::default(), cx);
            window.render_frame(cx);

            // Union AABB of First(20,30,20x20) + Second(60,50,20x20) is 60x40.
            let preview = app
                .update(cx, |app, cx| app.cross_doc_drop_preview_for_test(cx))
                .expect("drop preview box renders on Target Canvas B");
            assert!(
                (preview.0 - (120.0 - 30.0)).abs() < 1.0,
                "preview={preview:?}"
            );
            assert!(
                (preview.1 - (90.0 - 20.0)).abs() < 1.0,
                "preview={preview:?}"
            );
            assert!((preview.2 - 60.0).abs() < 1e-6);
            assert!((preview.3 - 40.0).abs() < 1e-6);

            // Pressing Shift without moving the mouse updates the preview box to canvas center.
            app.update(cx, |app, cx| {
                app.canvas_modifiers_changed(Modifiers::shift(), Some(window), cx);
            });
            window.render_frame(cx);
            let shift_preview = app
                .update(cx, |app, cx| app.cross_doc_drop_preview_for_test(cx))
                .expect("shift preview box renders centered");
            assert!((shift_preview.0 - (400.0 - 60.0) / 2.0).abs() < 1e-6);
            assert!((shift_preview.1 - (300.0 - 40.0) / 2.0).abs() < 1e-6);

            // Release without Shift at drop_doc_coords.
            let b_cursor_before = doc_history_cursor(&app, cx, &doc_b);
            mouse_up(window, target_b_drop, Modifiers::default(), cx);
            window.render_frame(cx);

            assert_eq!(doc_history_cursor(&app, cx, &doc_b), b_cursor_before + 1);
            let b_layers = content(&app, cx, &doc_b).layers;
            assert_eq!(b_layers.len(), 3);
            let copied_second = &b_layers[0];
            let copied_first = &b_layers[1];
            assert_eq!(copied_second.name, "Second");
            assert_eq!(copied_first.name, "First");
            assert!(
                (copied_second.transform.x - copied_first.transform.x - 40.0).abs() < 1e-6,
                "horizontal relative offset preserved"
            );
            assert!(
                (copied_second.transform.y - copied_first.transform.y - 20.0).abs() < 1e-6,
                "vertical relative offset preserved"
            );
            let group_center_x = copied_first.transform.x + 30.0;
            let group_center_y = copied_first.transform.y + 20.0;
            assert!((group_center_x - drop_doc_coords.0).abs() < 1.0);
            assert!((group_center_y - drop_doc_coords.1).abs() < 1.0);

            // Repeat full flow releasing with Shift held over Target Canvas B.
            app.update(cx, |app, cx| {
                app.activate_document(&doc_a, cx).expect("back to doc A");
            });
            window.render_frame(cx);
            let rows = layer_rows(&app, cx).0;
            let first_row = rows
                .iter()
                .find(|row| row.core_id.as_deref() == Some("first"))
                .expect("first row")
                .id;
            let second_row = rows
                .iter()
                .find(|row| row.core_id.as_deref() == Some("second"))
                .expect("second row")
                .id;
            app.update(cx, |app, cx| {
                app.state_for_test().update(cx, |state, _| {
                    state.selected_layers = vec![first_row, second_row];
                    state.selected_layer = second_row;
                });
                app.project_layers(cx);
            });
            window.render_frame(cx);
            let (bounds_a, placement_a) = page(window, (200, 150));
            let start_a = window_point(bounds_a, placement_a, (200, 150), 70.0, 60.0);
            mouse_down(window, start_a, Modifiers::default(), cx);
            mouse_move(window, tab_b, Modifiers::default(), cx);
            window.render_frame(cx);
            (target_b_drop, drop_doc_coords)
        })
        .expect("test window remains open");

    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(600));
    cx.run_until_parked();

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            app.read(cx).active_document_id_for_test().as_deref(),
            Some(doc_b.as_str())
        );
        mouse_move(window, target_b_drop, Modifiers::shift(), cx);
        mouse_up(window, target_b_drop, Modifiers::shift(), cx);
        window.render_frame(cx);

        let b_layers = content(&app, cx, &doc_b).layers;
        assert_eq!(b_layers.len(), 5);
        let centered_second = &b_layers[0];
        let centered_first = &b_layers[1];
        assert!(
            (centered_second.transform.x - centered_first.transform.x - 40.0).abs() < 1e-6,
            "shift-centered multi-layer copy preserves relative x offset"
        );
        assert!(
            (centered_second.transform.y - centered_first.transform.y - 20.0).abs() < 1e-6,
            "shift-centered multi-layer copy preserves relative y offset"
        );
        assert!((centered_first.transform.x - (400.0 - 60.0) / 2.0).abs() < 1e-6);
        assert!((centered_first.transform.y - (300.0 - 40.0) / 2.0).abs() < 1e-6);
        let _ = drop_doc_coords;
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn resize_and_rotate_handle_drags_over_tab_strip_do_not_trigger_cross_doc_drag(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, app, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        app.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("doc A");
        });
        let doc_a = app.read(cx).active_document_id_for_test().expect("doc A");
        add_colored_raster_layer(
            &app,
            &doc_a,
            TestRasterSpec {
                id: "box",
                name: "Box",
                size: (80, 60),
                pos: (60.0, 45.0),
                rgba: [180, 80, 40, 255],
                adjustment: None,
                locks: (false, None, None, None),
            },
            cx,
        );
        app.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("doc B");
            app.activate_document(&doc_a, cx).expect("doc A active");
        });
        let doc_b = app
            .read(cx)
            .open_tab_ids_for_test()
            .last()
            .cloned()
            .expect("doc B");
        set_tool(&app, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let box_row = layer_rows(&app, cx)
            .0
            .into_iter()
            .find(|row| row.core_id.as_deref() == Some("box"))
            .expect("box row")
            .id;
        select_layer(&app, cx, box_row);
        window.render_frame(cx);

        let (bounds, placement) = page(window, (200, 150));
        let tab_b = window
            .find(format!("document-tab-{doc_b}"))
            .bounds()
            .center();

        // SE resize corner at (140, 105).
        let se_corner = window_point(bounds, placement, (200, 150), 140.0, 105.0);
        mouse_down(window, se_corner, Modifiers::default(), cx);
        mouse_move(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(
            !app.read(cx).has_canvas_cross_doc_drag(),
            "resize drag must not promote to cross-doc drag"
        );
        assert!(!app.read(cx).state_for_test().read(cx).layer_drag_active);
        mouse_up(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert_eq!(layer_count(&app, cx, &doc_b), 1);

        // Rotate pin above top center of box at (100, 25).
        app.update(cx, |app, cx| {
            let _ = app.step_history(true, cx);
        });
        window.render_frame(cx);
        let rotate_point = window_point(bounds, placement, (200, 150), 100.0, 25.0);
        mouse_down(window, rotate_point, Modifiers::default(), cx);
        mouse_move(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(
            !app.read(cx).has_canvas_cross_doc_drag(),
            "rotate drag must not promote to cross-doc drag"
        );
        assert!(!app.read(cx).state_for_test().read(cx).layer_drag_active);
        mouse_up(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert_eq!(layer_count(&app, cx, &doc_b), 1);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn escape_window_deactivation_modal_and_off_canvas_release_cancel_cross_doc_drag_cleanly(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, app, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        app.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("doc A");
        });
        let doc_a = app.read(cx).active_document_id_for_test().expect("doc A");
        add_colored_raster_layer(
            &app,
            &doc_a,
            TestRasterSpec {
                id: "item",
                name: "Item",
                size: (40, 40),
                pos: (80.0, 55.0),
                rgba: [90, 180, 90, 255],
                adjustment: None,
                locks: (false, None, None, None),
            },
            cx,
        );
        app.update(cx, |app, cx| {
            app.create_document(200, 150, cx).expect("doc B");
            app.activate_document(&doc_a, cx).expect("doc A active");
        });
        let doc_b = app
            .read(cx)
            .open_tab_ids_for_test()
            .last()
            .cloned()
            .expect("doc B");
        set_tool(&app, cx, ToolId::Move, 1.0);
        window.render_frame(cx);
        let item_row = layer_rows(&app, cx)
            .0
            .into_iter()
            .find(|row| row.core_id.as_deref() == Some("item"))
            .expect("item row")
            .id;
        select_layer(&app, cx, item_row);
        window.render_frame(cx);

        let (bounds, placement) = page(window, (200, 150));
        let start = window_point(bounds, placement, (200, 150), 100.0, 75.0);
        let tab_b = window
            .find(format!("document-tab-{doc_b}"))
            .bounds()
            .center();

        // Escape cancels cleanly and preserves layer selection.
        mouse_down(window, start, Modifiers::default(), cx);
        mouse_move(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(app.read(cx).has_canvas_cross_doc_drag());
        app.update(cx, |app, cx| {
            app.cancel_canvas_gesture_action(&crate::app::canvas_input::CancelCanvasGesture, cx);
        });
        mouse_up(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(!app.read(cx).has_canvas_cross_doc_drag());
        assert!(!app.read(cx).state_for_test().read(cx).layer_drag_active);
        assert_eq!(
            app.read(cx).state_for_test().read(cx).layer_drag_hover_tab,
            None
        );
        assert_eq!(
            app.read(cx).state_for_test().read(cx).selected_layers,
            vec![item_row],
            "Escape during cross-doc drag cancels the drag without clearing selection"
        );
        assert_eq!(layer_count(&app, cx, &doc_b), 1);

        // Window deactivation cancels cleanly.
        mouse_down(window, start, Modifiers::default(), cx);
        mouse_move(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(app.read(cx).has_canvas_cross_doc_drag());
        app.update(cx, |app, cx| {
            app.handle_window_deactivated(window, cx);
        });
        window.render_frame(cx);
        assert!(!app.read(cx).has_canvas_cross_doc_drag());
        assert!(!app.read(cx).state_for_test().read(cx).layer_drag_active);
        assert_eq!(
            app.read(cx).state_for_test().read(cx).layer_drag_hover_tab,
            None
        );
        assert!(window.captured_hitbox().is_none());
        assert_eq!(layer_count(&app, cx, &doc_b), 1);

        // Opening a modal dialog cancels cleanly and releases pointer capture.
        mouse_down(window, start, Modifiers::default(), cx);
        mouse_move(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(app.read(cx).has_canvas_cross_doc_drag());
        app.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.open_dialog(DialogId::About));
        });
        window.render_frame(cx);
        assert!(!app.read(cx).has_canvas_cross_doc_drag());
        assert!(!app.read(cx).state_for_test().read(cx).layer_drag_active);
        assert_eq!(
            app.read(cx).state_for_test().read(cx).layer_drag_hover_tab,
            None
        );
        assert!(window.captured_hitbox().is_none());
        app.update(cx, |app, cx| {
            app.state_for_test()
                .update(cx, |state, _| state.active_dialog = None);
        });
        window.render_frame(cx);

        // Releasing off-canvas (over title bar) cancels cleanly with 0 mutations & 0 toasts.
        mouse_down(window, start, Modifiers::default(), cx);
        mouse_move(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(app.read(cx).has_canvas_cross_doc_drag());
        let off_canvas = point(px(5.0), px(5.0));
        mouse_move(window, off_canvas, Modifiers::default(), cx);
        mouse_up(window, off_canvas, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(!app.read(cx).has_canvas_cross_doc_drag());
        assert!(!app.read(cx).state_for_test().read(cx).layer_drag_active);
        assert_eq!(
            app.read(cx).state_for_test().read(cx).layer_drag_hover_tab,
            None
        );
        assert!(
            app.read(cx).state_for_test().read(cx).toasts.is_empty(),
            "off-canvas cancel emits no error toast"
        );
        assert_eq!(layer_count(&app, cx, &doc_b), 1);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn mounted_scrolled_tab_strip_clips_offscreen_tabs_for_pointer_hit_test(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, app, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        let ids = app.update(cx, |app, cx| {
            for _ in 0..10 {
                app.create_document(100, 100, cx).expect("tab document");
            }
            app.open_tab_ids_for_test()
        });
        window.render_frame(cx);

        let strip = app
            .read(cx)
            .state_for_test()
            .read(cx)
            .bounds
            .tab_strip
            .get()
            .expect("tab strip bounds recorded");
        let first_tab = window.find(format!("document-tab-{}", ids[0])).bounds();
        assert_eq!(
            app.update(cx, |app, cx| app.tab_at_point(first_tab.center(), cx)),
            Some(ids[0].clone()),
            "visible first tab hit-tests inside the tab strip"
        );
        let last_tab = window
            .find(format!("document-tab-{}", ids[ids.len() - 1]))
            .bounds();
        assert!(
            last_tab.origin.x >= strip.origin.x + strip.size.width,
            "ten extra tabs must overflow the visible tab strip"
        );
        assert_eq!(
            app.update(cx, |app, cx| app.tab_at_point(last_tab.center(), cx)),
            None,
            "scrolled-out last tab outside strip viewport must not hit-test"
        );
        window.scroll(
            format!("document-tab-{}", ids[0]),
            ScrollDelta::Pixels(point(px(-200.0), px(0.0))),
            cx,
        );
        window.render_frame(cx);
        let outside_right = point(
            strip.origin.x + strip.size.width + px(20.0),
            strip.center().y,
        );
        assert_eq!(
            app.update(cx, |app, cx| app.tab_at_point(outside_right, cx)),
            None,
            "point past the right edge of the clipped tab strip never hit-tests a tab"
        );
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn selected_background_with_unlocked_layer_keeps_marquee_in_doc_and_copies_on_tab_drop(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, app, _source) = mount_fixture_app(cx, &directory);
    cx.update_window(window.into(), |_, window, cx| {
        app.update(cx, |app, cx| {
            app.create_document(200, 200, cx).expect("doc a");
        });
        let doc_a = app
            .read(cx)
            .active_document_id_for_test()
            .expect("doc a id");
        add_colored_raster_layer(
            &app,
            &doc_a,
            TestRasterSpec {
                id: "item",
                name: "Item",
                size: (40, 40),
                pos: (120.0, 120.0),
                rgba: [40, 140, 240, 255],
                adjustment: None,
                locks: (false, None, None, None),
            },
            cx,
        );
        app.update(cx, |app, cx| {
            app.create_document(200, 200, cx).expect("doc b");
            app.activate_document(&doc_a, cx).expect("focus a");
        });
        let doc_b = app
            .read(cx)
            .open_tab_ids_for_test()
            .last()
            .cloned()
            .expect("doc b id");
        set_tool(&app, cx, ToolId::Move, 1.0);
        window.render_frame(cx);

        let rows = layer_rows(&app, cx).0;
        let item_row = rows
            .iter()
            .find(|row| row.core_id.as_deref() == Some("item"))
            .expect("item row")
            .id;
        let bg_core_id = content(&app, cx, &doc_a)
            .layers
            .iter()
            .find(|layer| layer.is_background == Some(true))
            .expect("background layer")
            .id
            .clone();
        let bg_row = rows
            .iter()
            .find(|row| row.core_id.as_deref() == Some(bg_core_id.as_str()))
            .expect("bg row")
            .id;
        select_layer(&app, cx, bg_row);
        window.render_frame(cx);

        // Clicking empty canvas with Background selected still deselects when unlocked layers exist.
        let (bounds, placement) = page(window, (200, 200));
        let empty_bg = window_point(bounds, placement, (200, 200), 20.0, 20.0);
        mouse_down(window, empty_bg, Modifiers::default(), cx);
        mouse_up(window, empty_bg, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(
            app.read(cx)
                .state_for_test()
                .read(cx)
                .selected_layers
                .is_empty(),
            "click on empty Background canvas deselects when an unlocked layer is present"
        );

        // Marquee dragging from empty Background canvas still selects the unlocked layer.
        select_layer(&app, cx, bg_row);
        window.render_frame(cx);
        let marquee_start = window_point(bounds, placement, (200, 200), 10.0, 10.0);
        let marquee_end = window_point(bounds, placement, (200, 200), 180.0, 180.0);
        mouse_down(window, marquee_start, Modifiers::default(), cx);
        mouse_move(window, marquee_end, Modifiers::default(), cx);
        mouse_up(window, marquee_end, Modifiers::default(), cx);
        window.render_frame(cx);
        assert_eq!(
            app.read(cx).state_for_test().read(cx).selected_layers,
            vec![item_row],
            "marquee drag from empty Background canvas selects unlocked layers in the same doc"
        );

        // Dragging selected Background onto another document tab cancels marquee and copies it.
        select_layer(&app, cx, bg_row);
        window.render_frame(cx);
        let history_a = doc_history_cursor(&app, cx, &doc_a);
        let tab_b = window
            .find(format!("document-tab-{doc_b}"))
            .bounds()
            .center();
        mouse_down(window, empty_bg, Modifiers::default(), cx);
        mouse_move(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);
        assert!(app.read(cx).has_canvas_cross_doc_drag());
        assert!(
            app.read(cx).move_marquee.is_none(),
            "promoting a Background drag to cross-doc clears any started marquee"
        );
        mouse_up(window, tab_b, Modifiers::default(), cx);
        window.render_frame(cx);

        assert_eq!(doc_history_cursor(&app, cx, &doc_a), history_a);
        assert_eq!(layer_count(&app, cx, &doc_b), 2);
        let copied_bg = &content(&app, cx, &doc_b).layers[0];
        assert_eq!(copied_bg.is_background, None);
        assert!(!copied_bg.locked);
    })
    .expect("test window remains open");
}

#[gpui_kit::test]
fn scaled_single_layer_canvas_drop_aligns_visual_center_with_preview(
    cx: &mut gpui_kit::TestAppContext,
) {
    let directory = TestDirectory::new();
    let (window, app, _source) = mount_fixture_app(cx, &directory);
    let doc_b = cx
        .update_window(window.into(), |_, window, cx| {
            app.update(cx, |app, cx| {
                app.create_document(200, 200, cx).expect("doc a");
            });
            let doc_a = app
                .read(cx)
                .active_document_id_for_test()
                .expect("doc a id");
            let pixels = [220u8, 60, 120, 255].repeat(40 * 30);
            app.update(cx, |app, cx| {
                app.seed_layer(&doc_a, "scaled", 40, 30, pixels)
                    .expect("seed scaled layer");
                app.apply_core_command(
                    &doc_a,
                    Command::AddLayerWithState {
                        id: "scaled".to_string(),
                        name: "Scaled".to_string(),
                        width: 40.0,
                        height: 30.0,
                        index: 0,
                        transform: Transform2D {
                            x: 30.0,
                            y: 40.0,
                            scale_x: 2.0,
                            scale_y: 1.5,
                            rotation: 0.35,
                            flip_h: false,
                            flip_v: false,
                        },
                        opacity: 1.0,
                        blend_mode: BlendMode::Normal,
                        visible: true,
                        locked: false,
                        layer_type: Some(LayerType::Raster),
                        shape_params: None,
                        text_data: None,
                        basic_adjustment: None,
                        lock_transparency: None,
                        lock_position: None,
                        lock_rotation: None,
                        mask: None,
                        clipping_mask: None,
                    },
                    true,
                    cx,
                )
                .expect("add scaled layer");
                app.create_document(300, 300, cx).expect("doc b");
                app.activate_document(&doc_a, cx).expect("focus a");
            });
            let doc_b = app
                .read(cx)
                .open_tab_ids_for_test()
                .last()
                .cloned()
                .expect("doc b id");
            set_tool(&app, cx, ToolId::Move, 1.0);
            window.render_frame(cx);

            let rows = layer_rows(&app, cx).0;
            let scaled_row = rows
                .iter()
                .find(|row| row.core_id.as_deref() == Some("scaled"))
                .expect("scaled row")
                .id;
            select_layer(&app, cx, scaled_row);
            window.render_frame(cx);

            let src_layer = content(&app, cx, &doc_a)
                .layers
                .into_iter()
                .find(|layer| layer.id == "scaled")
                .expect("scaled layer");
            let (fw, fh) = crate::app::transform_geometry::layer_frame_size(&src_layer);
            let (ax, ay, aw, ah) =
                crate::app::transform_geometry::layer_aabb(&src_layer.transform, fw, fh);
            let (bounds_a, placement_a) = page(window, (200, 200));
            let start = window_point(
                bounds_a,
                placement_a,
                (200, 200),
                (ax + aw / 2.0) as f32,
                (ay + ah / 2.0) as f32,
            );
            let tab_b = window
                .find(format!("document-tab-{doc_b}"))
                .bounds()
                .center();

            mouse_down(window, start, Modifiers::default(), cx);
            mouse_move(window, tab_b, Modifiers::default(), cx);
            window.render_frame(cx);
            assert!(app.read(cx).has_canvas_cross_doc_drag());
            doc_b
        })
        .expect("test window remains open");

    cx.background_executor
        .advance_clock(std::time::Duration::from_millis(600));
    cx.run_until_parked();

    cx.update_window(window.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            app.read(cx).active_document_id_for_test().as_deref(),
            Some(doc_b.as_str())
        );

        let (bounds_b, placement_b) = page(window, (300, 300));
        let target_doc = (180.0_f64, 140.0_f64);
        let drop_screen = window_point(
            bounds_b,
            placement_b,
            (300, 300),
            target_doc.0 as f32,
            target_doc.1 as f32,
        );
        mouse_move(window, drop_screen, Modifiers::default(), cx);
        window.render_frame(cx);

        let preview = app
            .update(cx, |app, cx| app.cross_doc_drop_preview_for_test(cx))
            .expect("drop preview visible over target canvas");
        mouse_up(window, drop_screen, Modifiers::default(), cx);
        window.render_frame(cx);

        let copied = &content(&app, cx, &doc_b).layers[0];
        let (frame_w, frame_h) = crate::app::transform_geometry::layer_frame_size(copied);
        let (x, y, w, h) =
            crate::app::transform_geometry::layer_aabb(&copied.transform, frame_w, frame_h);
        assert!(
            (x - preview.0).abs() < 1.0 && (y - preview.1).abs() < 1.0,
            "dropped AABB origin ({x}, {y}) matches preview ({}, {})",
            preview.0,
            preview.1
        );
        assert!(
            (w - preview.2).abs() < 1.0 && (h - preview.3).abs() < 1.0,
            "dropped AABB size ({w}, {h}) matches preview ({}, {})",
            preview.2,
            preview.3
        );
        assert!(
            ((x + w / 2.0) - target_doc.0).abs() < 2.0
                && ((y + h / 2.0) - target_doc.1).abs() < 2.0,
            "dropped visual center ({}, {}) aligns with drop point {target_doc:?}",
            x + w / 2.0,
            y + h / 2.0
        );
    })
    .expect("test window remains open");
}
